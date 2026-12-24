//! `fpv FILE`: decode on one thread, show on the main thread.
//!
//! ```text
//! decode thread ──(queue of up to 4 pictures)──▶ main thread
//!   file → pictures                               pacing → window
//! ```
//!
//! The queue is small on purpose. It smooths out uneven decode times, but a
//! 4K picture is 12 MB, and anything queued is memory and seek latency.

use crate::say;
use fpv_core::pacing::{Action, Pacer};
use fpv_decode::{ColorSpace, Frame, Layout, VideoReader};
use fpv_present::{color::Matrix, keys, Event, Picture, Plane, Window};
use std::collections::VecDeque;
use std::sync::mpsc::{sync_channel, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

const QUEUE_LEN: usize = 4;

pub struct Options {
    pub start_s: Option<f64>,
    /// Stop after this many seconds of video.
    pub length_s: Option<f64>,
    /// Quit as soon as the first picture is on screen (startup benchmark).
    pub first_frame_only: bool,
    /// Developer tool: save what the window shows after the first picture
    /// as a PPM image at this path.
    pub screenshot: Option<String>,
}

/// Messages from the decode thread.
enum Decoded {
    /// Sent once, first: size of the video, so the window can open while
    /// the first picture is still being decoded.
    Size(u32, u32),
    Frame(Frame),
    Failed(String),
}

pub fn play(path: &str, opts: Options) -> Result<(), String> {
    let t0 = Instant::now();
    let (tx, rx) = sync_channel::<Decoded>(QUEUE_LEN);
    let (path_owned, start_s) = (path.to_string(), opts.start_s);
    thread::Builder::new()
        .name("decode".into())
        .spawn(move || {
            let run = || -> Result<(), fpv_decode::Error> {
                let mut reader = VideoReader::open(&path_owned)?;
                let info = reader.info();
                if tx.send(Decoded::Size(info.width, info.height)).is_err() {
                    return Ok(());
                }
                if let Some(s) = start_s {
                    reader.seek(s)?;
                }
                while let Some(frame) = reader.next_frame()? {
                    // Blocks while the queue is full: decoding never runs
                    // far ahead of what is shown. Fails once the main
                    // thread has quit, which is our signal to stop.
                    if tx.send(Decoded::Frame(frame)).is_err() {
                        break;
                    }
                }
                Ok(())
            };
            if let Err(e) = run() {
                let _ = tx.send(Decoded::Failed(e.to_string()));
            }
        })
        .map_err(|e| e.to_string())?;

    let size = match rx.recv() {
        Ok(Decoded::Size(w, h)) => (w, h),
        Ok(Decoded::Failed(e)) => return Err(e),
        _ => return Err("decoder stopped before it started".into()),
    };
    let present = |e: fpv_present::Error| e.to_string();
    let mut window = Window::open(&format!("{path} - fpv"), size).map_err(present)?;
    say(format_args!(
        "FPVBENCH window_open ms={:.1}",
        t0.elapsed().as_secs_f64() * 1000.0
    ));

    let mut pacer = Pacer::default();
    let mut queue: VecDeque<Frame> = VecDeque::new();
    let mut decoder_done = false;
    let mut stats = Stats::default();
    let mut first_pts = None;
    let mut next_report = Instant::now() + Duration::from_millis(500);

    'run: loop {
        for event in window.pump().map_err(present)? {
            match event {
                Event::Close | Event::Key(keys::Q | keys::ESC) => break 'run,
                Event::Key(keys::F) => window.toggle_fullscreen(),
                Event::Key(_) => {}
            }
        }
        while queue.len() < QUEUE_LEN && !decoder_done {
            match rx.try_recv() {
                Ok(Decoded::Frame(f)) => queue.push_back(f),
                Ok(Decoded::Failed(e)) => return Err(e),
                Ok(Decoded::Size(..)) => {}
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => decoder_done = true,
            }
        }
        let Some(front) = queue.front() else {
            if decoder_done {
                break;
            }
            thread::sleep(Duration::from_millis(1));
            continue;
        };
        // A picture without a timestamp is shown as soon as possible.
        let now = t0.elapsed().as_secs_f64();
        let pts = front.pts_s().unwrap_or(now);
        let started = *first_pts.get_or_insert(pts);
        if opts.length_s.is_some_and(|len| pts - started >= len) {
            break;
        }
        match pacer.decide(pts, now, queue.len() > 1) {
            Action::Wait(s) => {
                // Short naps keep the window responsive while waiting.
                thread::sleep(Duration::from_secs_f64(s.min(0.005)));
            }
            Action::Drop => {
                queue.pop_front();
                stats.dropped += 1;
            }
            Action::Show => {
                let frame = queue.pop_front().expect("front exists");
                let begin = Instant::now();
                window.show(&picture(&frame)?).map_err(present)?;
                stats.shown(begin.elapsed().as_secs_f64() * 1000.0);
                if stats.shown == 1 {
                    say(format_args!("FPVBENCH first_frame"));
                    if let Some(path) = &opts.screenshot {
                        let (w, h, rgb) = window.screenshot();
                        // PPM: a three-line text header, then raw RGB bytes.
                        let mut file = format!("P6\n{w} {h}\n255\n").into_bytes();
                        file.extend_from_slice(&rgb);
                        std::fs::write(path, file).map_err(|e| format!("{path}: {e}"))?;
                    }
                    if opts.first_frame_only {
                        break;
                    }
                }
            }
        }
        if Instant::now() >= next_report {
            next_report += Duration::from_millis(500);
            stats.report("stats");
        }
    }
    stats.report("stats");
    Ok(())
}

/// Borrow a decoded frame as something the window can draw.
fn picture(frame: &Frame) -> Result<Picture<'_>, String> {
    if let Layout::Other(name) = frame.layout() {
        return Err(format!("pixel format {name} is not supported yet"));
    }
    let plane = |i| {
        let p = frame.plane(i);
        Plane {
            data: p.data,
            stride: p.stride,
            width: p.width,
            height: p.height,
        }
    };
    let matrix = match frame.color_space() {
        ColorSpace::Bt601 => Matrix::Bt601,
        ColorSpace::Bt709 => Matrix::Bt709,
        // Files that do not say: by convention HD is BT.709, smaller is BT.601.
        ColorSpace::Unknown if frame.height() >= 720 => Matrix::Bt709,
        ColorSpace::Unknown => Matrix::Bt601,
    };
    Ok(Picture {
        planes: [plane(0), plane(1), plane(2)],
        matrix,
        full_range: frame.full_range(),
    })
}

/// Running totals, printed as marker lines for fpv-bench (and for humans).
#[derive(Default)]
struct Stats {
    shown: u64,
    dropped: u64,
    /// Time spent in upload + draw + present, summed and worst case.
    show_ms_sum: f64,
    show_ms_max: f64,
}

impl Stats {
    fn shown(&mut self, ms: f64) {
        self.shown += 1;
        self.show_ms_sum += ms;
        self.show_ms_max = self.show_ms_max.max(ms);
    }

    fn report(&self, event: &str) {
        say(format_args!(
            "FPVBENCH {event} shown={} drop_vo={} drop_dec=0 mistimed=0 delayed=0 avsync=0 \
             show_ms_avg={:.2} show_ms_max={:.2}",
            self.shown,
            self.dropped,
            self.show_ms_sum / self.shown.max(1) as f64,
            self.show_ms_max
        ));
    }
}
