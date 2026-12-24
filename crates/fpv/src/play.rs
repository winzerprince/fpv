//! Playing one file: picture, sound, and the controls.
//!
//! ```text
//! video thread ──(queue, max 4 pictures)──▶ main thread ──▶ window
//!   own file handle, decodes pictures        pacing, keys
//!
//! audio thread ──(ring, 1 s of samples)───▶ PipeWire callback ──▶ speakers
//!   own file handle, decodes sound                 │
//!                                                  └─▶ audio clock ──▶ main thread
//! ```
//!
//! The two decode threads open the file separately and share nothing, so
//! slow video decoding can never hold up the sound (decision 0005). The
//! main thread shows each picture when the audio clock reaches its time.
//!
//! Seeking uses a counter called the *epoch*. Every seek adds one; every
//! picture and every clock reading says which epoch it belongs to, and
//! anything from an older epoch is ignored. That makes rapid repeated
//! seeks safe without any locking.

use crate::osd::{self, Hit, Mode};
use crate::say;
use fpv_audio as audio;
use fpv_core::clock::MediaClock;
use fpv_core::pacing::{decide, Action};
use fpv_decode::{AudioReader, ColorSpace, Frame, Layout, SeekTo, VideoReader};
use fpv_present::{color::Matrix, keys, Event, Picture, Plane, Rect, Window};
use std::collections::VecDeque;
use std::sync::mpsc::{self, sync_channel, Receiver, Sender, SyncSender, TrySendError};
use std::thread;
use std::time::{Duration, Instant};

const QUEUE_LEN: usize = 4;
const SMALL_STEP_S: f64 = 5.0;
const BIG_STEP_S: f64 = 60.0;
/// How long the controls (and the mouse cursor) stay after the last
/// mouse movement or key press.
const OSD_LINGER: Duration = Duration::from_millis(2500);
/// If the audio clock stands still this long while playing, the sound
/// system has stopped asking for samples; carry on without it.
const AUDIO_STALL_LIMIT: Duration = Duration::from_millis(1500);
/// Picture this far behind the sound means decoding cannot keep up at all.
const CATCH_UP_LATE_S: f64 = 1.0;
/// Give a catch-up jump this long to take effect before trying another.
const CATCH_UP_PAUSE: Duration = Duration::from_secs(3);

pub struct Options {
    pub start_s: Option<f64>,
    /// Stop after this many seconds of video (benchmarks).
    pub length_s: Option<f64>,
    /// Quit as soon as the first picture is on screen (startup benchmark).
    pub first_frame_only: bool,
    /// Developer tool: save what the window shows after the first picture
    /// as a PPM image at this path.
    pub screenshot: Option<String>,
    pub no_audio: bool,
    /// Print the player's internal state twice a second.
    pub debug: bool,
    /// Files the user is likely to open next (previous and next in the
    /// folder). They are opened in the background so switching is instant.
    pub neighbours: Vec<String>,
}

/// What survives from one file to the next.
pub struct Context {
    /// The window is kept open across files: no flicker, no setup cost.
    pub window: Option<Window>,
    /// Neighbouring files already opened, each with its first pictures
    /// decoded and waiting.
    pub warm: Vec<(String, VideoSession)>,
    /// 0.0 to 1.0.
    pub volume: f32,
    /// When the user asked to change file (to report how long it took).
    pub switch_started: Option<Instant>,
    /// Things to do by itself: (seconds after the very first picture,
    /// action), in time order. For tests and benchmarks; carries on across files.
    pub script: Vec<(f64, Step)>,
    /// When the on-screen controls are shown.
    pub osd: Mode,
    /// When the very first picture appeared.
    pub script_origin: Option<Instant>,
}

/// Why playback of this file stopped.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Outcome {
    Quit,
    Ended,
    Next,
    Previous,
}

// ------------------------------------------------------------ video thread

enum VideoCmd {
    Seek {
        target: f64,
        to: SeekTo,
        epoch: u64,
    },
    /// The picture has fallen far behind the sound: skip ahead to the first
    /// keyframe after `target` without restarting anything else.
    CatchUp {
        target: f64,
    },
}

enum Decoded {
    /// Sent once, first: size and length of the video, so the window can
    /// open while the first picture is still being decoded.
    Info {
        size: (u32, u32),
        duration_s: f64,
    },
    Frame(u64, Frame),
    /// No more pictures in this epoch.
    End(u64),
    Failed(String),
}

fn video_thread(
    path: String,
    start_s: Option<f64>,
    tx: SyncSender<Decoded>,
    cmds: Receiver<VideoCmd>,
) -> Result<(), fpv_decode::Error> {
    let mut reader = VideoReader::open(&path)?;
    let info = reader.info();
    let _ = tx.send(Decoded::Info {
        size: (info.width, info.height),
        duration_s: info.duration_s,
    });
    if let Some(s) = start_s {
        reader.seek(s, SeekTo::Before)?;
    }
    let mut epoch = 0;
    let mut pending: Vec<VideoCmd> = Vec::new();
    let mut ended = false;
    loop {
        pending.extend(cmds.try_iter());
        if ended && pending.is_empty() {
            // Nothing to decode: sleep until asked to seek (or until the
            // main thread goes away, which ends this thread).
            match cmds.recv() {
                Ok(cmd) => pending.push(cmd),
                Err(_) => return Ok(()),
            }
        }
        // Only the newest command matters: each one says where to go next.
        if let Some(cmd) = pending.drain(..).next_back() {
            match cmd {
                VideoCmd::Seek {
                    target,
                    to,
                    epoch: new_epoch,
                } => {
                    // "First keyframe after" fails near the end of a file; fall back.
                    if reader.seek(target, to).is_err() {
                        reader.seek(target, SeekTo::Before)?;
                    }
                    epoch = new_epoch;
                    ended = false;
                }
                // No keyframe ahead (near the end): just keep decoding.
                VideoCmd::CatchUp { target } => {
                    let _ = reader.seek(target, SeekTo::After);
                }
            }
        }
        let mut message = match reader.next_frame()? {
            Some(frame) => Decoded::Frame(epoch, frame),
            None => {
                ended = true;
                Decoded::End(epoch)
            }
        };
        // Wait for room in the queue, but keep listening: a seek makes
        // this picture worthless, so drop it and go seek.
        loop {
            match tx.try_send(message) {
                Ok(()) => break,
                Err(TrySendError::Disconnected(_)) => return Ok(()),
                Err(TrySendError::Full(back)) => {
                    message = back;
                    if let Ok(cmd) = cmds.try_recv() {
                        pending.push(cmd);
                        break;
                    }
                    thread::sleep(Duration::from_millis(2));
                }
            }
        }
    }
}

// ------------------------------------------------------------ audio thread

enum AudioCmd {
    /// Begin (or restart, after a seek) sound at this media time.
    Start { at: f64, epoch: u64 },
}

/// What the audio thread tells the main thread once it knows.
enum AudioSetup {
    Ready(audio::Output),
    /// File has no sound, or the sound system is unavailable.
    Silent,
}

fn audio_thread(path: String, setup: Sender<AudioSetup>, cmds: Receiver<AudioCmd>) {
    let opened = AudioReader::open(&path)
        .map_err(|e| e.to_string())
        .and_then(|reader| reader.ok_or_else(|| "no sound in this file".to_string()))
        .and_then(|reader| audio::open().map(|(out, writer)| (reader, out, writer)));
    let (mut reader, mut writer) = match opened {
        Ok((reader, output, writer)) => {
            let _ = setup.send(AudioSetup::Ready(output));
            (reader, writer)
        }
        Err(e) => {
            eprintln!("fpv: playing without sound: {e}");
            let _ = setup.send(AudioSetup::Silent);
            return;
        }
    };

    let mut samples: Vec<f32> = Vec::new();
    let mut offset = 0;
    let mut active = false;
    loop {
        let cmd = if active {
            cmds.try_recv().ok()
        } else {
            match cmds.recv() {
                Ok(cmd) => Some(cmd),
                Err(_) => return, // main thread is gone
            }
        };
        if let Some(AudioCmd::Start { at, epoch }) = cmd {
            samples.clear();
            offset = 0;
            active = false;
            if reader.seek(at).is_err() {
                continue;
            }
            if let Ok(Some(chunk)) = reader.next_chunk() {
                let pts = chunk.pts_s.unwrap_or(at);
                samples = chunk.samples;
                // The chunk may begin a little before `at`; skip that part
                // so sound and picture start at exactly the same moment.
                if at > pts {
                    let skip = ((at - pts) * f64::from(audio::RATE)) as usize * audio::CHANNELS;
                    offset = skip.min(samples.len());
                }
                active = writer.restart(epoch, pts.max(at));
            }
            continue;
        }
        if offset >= samples.len() {
            match reader.next_chunk() {
                Ok(Some(chunk)) => {
                    samples = chunk.samples;
                    offset = 0;
                }
                // End of file (or a broken stream): let the clock run on.
                Ok(None) | Err(_) => {
                    writer.end();
                    active = false;
                    continue;
                }
            }
        }
        let taken = writer.push(&samples[offset..]);
        offset += taken;
        if taken == 0 {
            // Ring is full: about a second is queued. Nap, then top up.
            thread::sleep(Duration::from_millis(5));
        }
    }
}

// ------------------------------------------------------------- main thread

/// Where "now" comes from.
enum Master {
    /// The audio thread has not reported yet.
    Pending,
    Audio(audio::Output),
    /// No sound: a stopwatch, valid for the given epoch.
    Wall(MediaClock, u64),
}

struct Player {
    window: Window,
    name: String,
    opts: Options,
    t0: Instant,
    frames: Receiver<Decoded>,
    video_cmds: Sender<VideoCmd>,
    audio_cmds: Sender<AudioCmd>,
    audio_setup: Receiver<AudioSetup>,
    master: Master,
    /// A clock start we could not apply yet because `master` was pending.
    deferred_sync: Option<(f64, u64)>,
    queue: VecDeque<Frame>,
    epoch: u64,
    /// True from a seek (or start) until its first picture is shown.
    awaiting_first: bool,
    video_ended: bool,
    paused: bool,
    volume: f32,
    muted: bool,
    warm: Vec<(String, VideoSession)>,
    script: Vec<(f64, Step)>,
    script_origin: Option<Instant>,
    osd: Mode,
    /// The controls stay visible until this moment (in `Mode::Auto`).
    osd_until: Instant,
    /// The rectangles currently handed to the window.
    overlay: Vec<Rect>,
    cursor_visible: bool,
    clicks: osd::Clicks,
    /// True once the neighbours have been opened in the background.
    preloaded: bool,
    switch_started: Option<Instant>,
    /// Timestamp of the picture on screen.
    position_s: f64,
    duration_s: f64,
    first_pts: Option<f64>,
    stats: Stats,
    /// When the first picture appeared (scripted keys count from here).
    first_shown: Option<Instant>,
    /// When the latest seek was asked for, until its picture shows.
    seek_started: Option<Instant>,
    /// Last clock reading and when it last changed (stall watchdog).
    clock_seen: (f64, Instant),
    last_catch_up: Option<Instant>,
}

/// Returns why playback stopped, and the volume the user left it at (so
/// it carries over to the next file).
/// A video decode thread and the two channels to talk to it. Dropping it
/// closes the channels, which makes the thread exit.
pub struct VideoSession {
    frames: Receiver<Decoded>,
    cmds: Sender<VideoCmd>,
}

impl VideoSession {
    /// Open `path` on a new thread and start decoding. The thread fills
    /// its small queue (4 pictures) and then sleeps until someone takes
    /// them, so an unused session costs memory but no CPU.
    pub fn spawn(path: &str, start_s: Option<f64>) -> Result<Self, String> {
        let (frame_tx, frames) = sync_channel::<Decoded>(QUEUE_LEN);
        let (cmds, cmd_rx) = mpsc::channel();
        let path = path.to_string();
        spawn("video-decode", move || {
            let failures = frame_tx.clone();
            if let Err(e) = video_thread(path, start_s, frame_tx, cmd_rx) {
                let _ = failures.send(Decoded::Failed(e.to_string()));
            }
        })?;
        Ok(Self { frames, cmds })
    }
}

pub fn play(path: &str, opts: Options, ctx: &mut Context) -> Result<Outcome, String> {
    let t0 = Instant::now();
    // Use the session opened ahead of time for this file, if there is one.
    let warm_index = ctx.warm.iter().position(|(p, _)| p == path);
    let session = match warm_index {
        Some(i) if opts.start_s.is_none() => ctx.warm.swap_remove(i).1,
        _ => VideoSession::spawn(path, opts.start_s)?,
    };
    // Keep only sessions that are still neighbours of the new file.
    ctx.warm.retain(|(p, _)| opts.neighbours.contains(p));
    let VideoSession {
        frames,
        cmds: video_cmds,
    } = session;
    let (audio_cmds, audio_cmd_rx) = mpsc::channel();
    let (setup_tx, audio_setup) = mpsc::channel();
    if opts.no_audio {
        let _ = setup_tx.send(AudioSetup::Silent);
    } else {
        let p = path.to_string();
        spawn("audio-decode", move || {
            audio_thread(p, setup_tx, audio_cmd_rx)
        })?;
    }

    let (size, duration_s) = match frames.recv() {
        Ok(Decoded::Info { size, duration_s }) => (size, duration_s),
        Ok(Decoded::Failed(e)) => return Err(e),
        _ => return Err("decoder stopped before it started".into()),
    };
    let name = std::path::Path::new(path)
        .file_name()
        .map_or(path.to_string(), |n| n.to_string_lossy().into_owned());
    let window = match ctx.window.take() {
        Some(window) => window,
        None => Window::open(&format!("{name} - fpv"), size).map_err(|e| e.to_string())?,
    };
    say(format_args!("FPVBENCH window_open ms={:.1}", ms_since(t0)));

    Player {
        window,
        name,
        opts,
        t0,
        frames,
        video_cmds,
        audio_cmds,
        audio_setup,
        master: Master::Pending,
        deferred_sync: None,
        queue: VecDeque::new(),
        epoch: 0,
        awaiting_first: true,
        video_ended: false,
        paused: false,
        volume: ctx.volume.clamp(0.0, 1.0),
        muted: false,
        warm: std::mem::take(&mut ctx.warm),
        script: std::mem::take(&mut ctx.script),
        script_origin: ctx.script_origin,
        osd: ctx.osd,
        osd_until: Instant::now(),
        overlay: Vec::new(),
        cursor_visible: true,
        clicks: osd::Clicks::default(),
        preloaded: false,
        switch_started: ctx.switch_started.take(),
        position_s: 0.0,
        duration_s,
        first_pts: None,
        stats: Stats::default(),
        first_shown: None,
        seek_started: None,
        clock_seen: (f64::NAN, Instant::now()),
        last_catch_up: None,
    }
    .run(ctx)
}

fn spawn(name: &str, f: impl FnOnce() + Send + 'static) -> Result<(), String> {
    thread::Builder::new()
        .name(name.into())
        .spawn(f)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

fn ms_since(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

impl Player {
    fn run(mut self, ctx: &mut Context) -> Result<Outcome, String> {
        let outcome = self.run_loop();
        self.stats.report(self.gaps());
        // Hand the long-lived parts back for the next file.
        ctx.warm = self.warm;
        ctx.script = self.script;
        ctx.script_origin = self.script_origin;
        ctx.osd = self.osd;
        // Leave the window clean for the next file.
        self.window.set_overlay(&[]);
        self.window.set_cursor_visible(true);
        ctx.window = Some(self.window);
        ctx.volume = self.volume;
        outcome
    }

    /// Open the neighbouring files in the background, shortly after this
    /// one has started, so their first pictures are ready if the user
    /// flips to them. Waiting a moment keeps this file's own start fast.
    fn preload_neighbours(&mut self) {
        let settled = self
            .first_shown
            .is_some_and(|t| t.elapsed() > Duration::from_millis(300));
        if self.preloaded || !settled {
            return;
        }
        self.preloaded = true;
        for path in &self.opts.neighbours {
            if !self.warm.iter().any(|(p, _)| p == path) {
                if let Ok(session) = VideoSession::spawn(path, None) {
                    self.warm.push((path.clone(), session));
                }
            }
        }
    }

    fn run_loop(&mut self) -> Result<Outcome, String> {
        let present = |e: fpv_present::Error| e.to_string();
        let mut next_report = Instant::now() + Duration::from_millis(500);
        loop {
            for event in self.window.pump().map_err(present)? {
                if let Some(outcome) = self.handle(event) {
                    return Ok(outcome);
                }
            }
            // Replay scripted key presses whose time has come.
            while let (Some(t0), Some(&(at, step))) = (self.script_origin, self.script.first()) {
                if t0.elapsed().as_secs_f64() < at {
                    break;
                }
                self.script.remove(0);
                let (w, h) = self.window.size();
                let at_fraction = |fx: f32, fy: f32| Event::Click {
                    x: fx * w as f32,
                    y: fy * h as f32,
                };
                let events = match step {
                    Step::Key(key) => vec![Event::Key(key)],
                    Step::Click(fx, fy) => vec![at_fraction(fx, fy)],
                    Step::DoubleClick => vec![at_fraction(0.5, 0.4), at_fraction(0.5, 0.4)],
                    Step::Shot => {
                        self.refresh_osd()?;
                        self.save_screenshot()?;
                        Vec::new()
                    }
                };
                for event in events {
                    if let Some(outcome) = self.handle(event) {
                        return Ok(outcome);
                    }
                }
            }
            self.refresh_osd()?;
            self.poll_audio_setup();
            self.take_decoded()?;
            self.preload_neighbours();

            if Instant::now() >= next_report {
                next_report += Duration::from_millis(500);
                self.stats.report(self.gaps());
                self.update_title();
                if self.opts.debug {
                    self.print_debug();
                }
            }

            let Some(front) = self.queue.front() else {
                if self.video_ended && !self.awaiting_first {
                    return Ok(Outcome::Ended);
                }
                thread::sleep(Duration::from_millis(1));
                continue;
            };
            let pts = front.pts_s().unwrap_or(self.position_s);

            if self.awaiting_first {
                // First picture after start or seek: show it at once (the
                // user sees the result immediately), then start the clock
                // from its timestamp so sound and picture line up.
                self.show_front()?;
                self.awaiting_first = false;
                self.start_clock_at(pts);
                self.first_shown.get_or_insert_with(Instant::now);
                self.script_origin.get_or_insert_with(Instant::now);
                if let Some(asked) = self.seek_started.take() {
                    say(format_args!(
                        "FPVBENCH seek ms={:.1} to={pts:.2}",
                        ms_since(asked)
                    ));
                }
                if self.stats.shown == 1 {
                    say(format_args!("FPVBENCH first_frame"));
                    if let Some(asked) = self.switch_started.take() {
                        say(format_args!("FPVBENCH switch ms={:.1}", ms_since(asked)));
                    }
                    // With a scripted "shot" the picture is saved then instead.
                    if !self.script.iter().any(|(_, s)| *s == Step::Shot) {
                        self.save_screenshot()?;
                    }
                    if self.opts.first_frame_only {
                        return Ok(Outcome::Quit);
                    }
                }
                continue;
            }
            let started = *self.first_pts.get_or_insert(pts);
            if self.opts.length_s.is_some_and(|len| pts - started >= len) {
                return Ok(Outcome::Quit);
            }
            if self.paused {
                self.clock_seen.1 = Instant::now();
                thread::sleep(Duration::from_millis(5));
                continue;
            }
            let now = self.master_time();
            if self.audio_stalled(now) {
                continue;
            }
            let Some(now) = now else {
                // Sound for this epoch has not started yet.
                thread::sleep(Duration::from_millis(1));
                continue;
            };
            match decide(pts, now, self.queue.len() > 1) {
                // Short naps keep the window responsive while waiting.
                Action::Wait(s) => thread::sleep(Duration::from_secs_f64(s.min(0.005))),
                Action::Drop => {
                    self.queue.pop_front();
                    self.stats.dropped += 1;
                }
                Action::Show => {
                    self.stats.drift(now - pts);
                    self.show_front()?;
                    self.catch_up_if_hopeless(now - pts, now);
                }
            }
        }
    }

    fn save_screenshot(&mut self) -> Result<(), String> {
        let Some(path) = &self.opts.screenshot else {
            return Ok(());
        };
        let (w, h, rgb) = self.window.screenshot();
        // PPM: a three-line text header, then raw RGB bytes.
        let mut file = format!("P6\n{w} {h}\n255\n").into_bytes();
        file.extend_from_slice(&rgb);
        std::fs::write(path, file).map_err(|e| format!("{path}: {e}"))
    }

    fn osd_view(&self) -> osd::View {
        osd::View {
            position_s: self.position_s,
            duration_s: self.duration_s,
            paused: self.paused,
            volume: self.volume,
            muted: self.muted,
        }
    }

    fn osd_visible(&self) -> bool {
        match self.osd {
            Mode::Always => true,
            Mode::Off => false,
            // While paused the controls stay: nothing else shows the state.
            Mode::Auto => self.paused || Instant::now() < self.osd_until,
        }
    }

    /// Bring the controls on screen in line with the player's state.
    /// Cheap: the rectangle list is rebuilt, but the window is only
    /// touched when the list actually changed.
    fn refresh_osd(&mut self) -> Result<(), String> {
        let rects = if self.osd_visible() {
            osd::draw(self.window.size(), &self.osd_view())
        } else {
            Vec::new()
        };
        if rects != self.overlay {
            self.window.set_overlay(&rects);
            self.overlay = rects;
            // While playing, the next picture carries the new controls
            // within a frame. Otherwise nothing would redraw, so do it now.
            if self.paused || self.queue.is_empty() {
                self.window.redraw().map_err(|e| e.to_string())?;
            }
        }
        // The cursor hides together with the controls, like in other players.
        let cursor = self.paused || Instant::now() < self.osd_until;
        if cursor != self.cursor_visible {
            self.cursor_visible = cursor;
            self.window.set_cursor_visible(cursor);
        }
        Ok(())
    }

    /// Dropping late pictures only helps when newer ones are waiting. If
    /// decoding itself is slower than real time, nothing is waiting and
    /// the picture slides further and further behind the sound. Past one
    /// second we give up on the pictures in between: the video decoder
    /// jumps to the first keyframe ahead of the sound, and the sound plays
    /// on untouched. Rough, but in sync; without it the gap grows forever.
    fn catch_up_if_hopeless(&mut self, late_by: f64, now: f64) {
        let rested = self
            .last_catch_up
            .is_none_or(|t| t.elapsed() > CATCH_UP_PAUSE);
        if late_by > CATCH_UP_LATE_S && rested {
            self.last_catch_up = Some(Instant::now());
            self.stats.catch_ups += 1;
            self.queue.clear();
            let _ = self.video_cmds.send(VideoCmd::CatchUp { target: now });
        }
    }

    /// Watchdog: the picture waits for the audio clock, so a clock that
    /// never moves would freeze the picture for good. If that happens
    /// (sound server hung, device unplugged), switch to a stopwatch and
    /// keep playing silently. Returns true if it switched.
    fn audio_stalled(&mut self, now: Option<f64>) -> bool {
        let reading = now.unwrap_or(f64::NEG_INFINITY);
        if reading != self.clock_seen.0 {
            self.clock_seen = (reading, Instant::now());
            return false;
        }
        if !matches!(self.master, Master::Audio(_))
            || self.clock_seen.1.elapsed() < AUDIO_STALL_LIMIT
        {
            return false;
        }
        eprintln!("fpv: sound stopped responding; continuing without it");
        let wall = self.t0.elapsed().as_secs_f64();
        // Dropping the old `Master::Audio` closes the sound stream.
        self.master = Master::Wall(MediaClock::new(wall, self.position_s), self.epoch);
        true
    }

    fn show_front(&mut self) -> Result<(), String> {
        let frame = self.queue.pop_front().expect("caller checked");
        let begin = Instant::now();
        self.window
            .show(&picture(&frame)?)
            .map_err(|e| e.to_string())?;
        self.stats.shown(ms_since(begin));
        if let Some(pts) = frame.pts_s() {
            self.position_s = pts;
        }
        Ok(())
    }

    fn poll_audio_setup(&mut self) {
        if !matches!(self.master, Master::Pending) {
            return;
        }
        self.master = match self.audio_setup.try_recv() {
            Ok(AudioSetup::Ready(output)) => Master::Audio(output),
            Ok(AudioSetup::Silent) | Err(mpsc::TryRecvError::Disconnected) => {
                Master::Wall(MediaClock::new(0.0, 0.0), u64::MAX)
            }
            Err(mpsc::TryRecvError::Empty) => return,
        };
        self.apply_volume();
        if let Master::Audio(output) = &self.master {
            output.set_paused(self.paused);
        }
        if let Some((pts, epoch)) = self.deferred_sync.take() {
            if epoch == self.epoch {
                self.start_clock_at(pts);
            }
        }
    }

    fn take_decoded(&mut self) -> Result<(), String> {
        while self.queue.len() < QUEUE_LEN {
            match self.frames.try_recv() {
                // Anything from before the latest seek is stale: ignore it.
                Ok(Decoded::Frame(epoch, frame)) if epoch == self.epoch => {
                    self.queue.push_back(frame)
                }
                Ok(Decoded::End(epoch)) if epoch == self.epoch => self.video_ended = true,
                Ok(Decoded::Failed(e)) => return Err(e),
                Ok(_) => {}
                Err(_) => break,
            }
        }
        Ok(())
    }

    /// Declare: "the picture at `pts` is on screen right now".
    fn start_clock_at(&mut self, pts: f64) {
        let wall = self.t0.elapsed().as_secs_f64();
        match &mut self.master {
            Master::Pending => self.deferred_sync = Some((pts, self.epoch)),
            Master::Audio(_) => {
                let _ = self.audio_cmds.send(AudioCmd::Start {
                    at: pts,
                    epoch: self.epoch,
                });
            }
            Master::Wall(clock, epoch) => {
                clock.set(wall, pts);
                *epoch = self.epoch;
            }
        }
    }

    /// Current media time, or `None` if the clock for this epoch is not running yet.
    fn master_time(&self) -> Option<f64> {
        match &self.master {
            Master::Pending => None,
            Master::Audio(output) => output.position(self.epoch),
            Master::Wall(clock, epoch) => {
                (*epoch == self.epoch).then(|| clock.now(self.t0.elapsed().as_secs_f64()))
            }
        }
    }

    fn print_debug(&self) {
        let audio = match &self.master {
            Master::Audio(output) => output.debug(),
            Master::Wall(..) => "wall clock".into(),
            Master::Pending => "pending".into(),
        };
        eprintln!(
            "fpv debug: epoch={} queue={} video_ended={} awaiting_first={} paused={} \
             master={:?} position={:.3} | audio: {audio}",
            self.epoch,
            self.queue.len(),
            self.video_ended,
            self.awaiting_first,
            self.paused,
            self.master_time(),
            self.position_s,
        );
    }

    fn gaps(&self) -> u64 {
        match &self.master {
            Master::Audio(output) => output.gaps(),
            _ => 0,
        }
    }

    /// React to a key or window event. `Some` means stop playing this file.
    fn handle(&mut self, event: Event) -> Option<Outcome> {
        // Any sign of life from the user brings the controls back.
        self.osd_until = Instant::now() + OSD_LINGER;
        let key = match event {
            Event::Close => return Some(Outcome::Quit),
            Event::PointerMove { .. } => return None,
            Event::Click { x, y } => {
                self.click(x, y);
                return None;
            }
            Event::Key(key) => key,
        };
        match key {
            keys::Q => return Some(Outcome::Quit),
            // Esc leaves fullscreen first, like other players; then quits.
            keys::ESC if self.window.is_fullscreen() => self.window.toggle_fullscreen(),
            keys::ESC => return Some(Outcome::Quit),
            keys::O => self.osd = self.osd.next(),
            keys::N | keys::PAGE_DOWN => return Some(Outcome::Next),
            keys::P | keys::PAGE_UP => return Some(Outcome::Previous),
            keys::F => self.window.toggle_fullscreen(),
            keys::SPACE => self.set_paused(!self.paused),
            keys::RIGHT => self.seek_by(SMALL_STEP_S),
            keys::LEFT => self.seek_by(-SMALL_STEP_S),
            keys::UP => self.seek_by(BIG_STEP_S),
            keys::DOWN => self.seek_by(-BIG_STEP_S),
            keys::NUM_0 => self.change_volume(0.05),
            keys::NUM_9 => self.change_volume(-0.05),
            keys::M => {
                self.muted = !self.muted;
                self.apply_volume();
            }
            _ => return None,
        }
        self.update_title();
        None
    }

    fn click(&mut self, x: f32, y: f32) {
        let on_controls = if self.overlay.is_empty() {
            None
        } else {
            osd::hit(self.window.size(), &self.osd_view(), x, y)
        };
        match on_controls {
            Some(Hit::PlayPause) => self.set_paused(!self.paused),
            Some(Hit::Seek(fraction)) => {
                self.seek_to(fraction * self.duration_s, SeekTo::Before);
            }
            Some(Hit::Volume(level)) => {
                self.volume = level;
                self.muted = false;
                self.apply_volume();
            }
            // On the video itself: a double click toggles fullscreen.
            None => {
                let now = self.t0.elapsed().as_secs_f64();
                if self.clicks.is_double(now, x, y) {
                    self.window.toggle_fullscreen();
                }
            }
        }
    }

    fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
        self.clock_seen.1 = Instant::now();
        let wall = self.t0.elapsed().as_secs_f64();
        match &mut self.master {
            Master::Audio(output) => output.set_paused(paused),
            Master::Wall(clock, _) => clock.set_paused(wall, paused),
            Master::Pending => {}
        }
    }

    fn seek_by(&mut self, delta_s: f64) {
        // Going forward, land on the first keyframe after the target, or a
        // short hop could fall back onto the keyframe we already passed.
        let to = if delta_s > 0.0 {
            SeekTo::After
        } else {
            SeekTo::Before
        };
        self.seek_to(self.position_s + delta_s, to);
    }

    fn seek_to(&mut self, target_s: f64, to: SeekTo) {
        let mut target = target_s.max(0.0);
        if self.duration_s > 0.0 {
            target = target.min(self.duration_s);
        }
        self.epoch += 1;
        // Keep the oldest start time if seeks pile up: the user has been
        // waiting since the first key press.
        self.seek_started.get_or_insert_with(Instant::now);
        self.queue.clear();
        self.video_ended = false;
        self.awaiting_first = true;
        let _ = self.video_cmds.send(VideoCmd::Seek {
            target,
            to,
            epoch: self.epoch,
        });
    }

    fn change_volume(&mut self, by: f32) {
        self.volume = (self.volume + by).clamp(0.0, 1.0);
        self.muted = false;
        self.apply_volume();
    }

    fn apply_volume(&self) {
        if let Master::Audio(output) = &self.master {
            // Squared: loudness perception is not linear, and this makes
            // each key press feel like an even step.
            let gain = if self.muted {
                0.0
            } else {
                self.volume * self.volume
            };
            output.set_volume(gain);
        }
    }

    fn update_title(&mut self) {
        let clock = |s: f64| {
            let s = s.max(0.0) as u64;
            if s >= 3600 {
                format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
            } else {
                format!("{}:{:02}", s / 60, s % 60)
            }
        };
        let sound = match (&self.master, self.muted) {
            (Master::Audio(_), true) => "muted".to_string(),
            (Master::Audio(_), false) => format!("vol {:.0}%", self.volume * 100.0),
            _ => "no sound".to_string(),
        };
        let title = format!(
            "{} {} / {} · {} · {} - fpv",
            if self.paused { "⏸" } else { "▶" },
            clock(self.position_s),
            clock(self.duration_s),
            sound,
            self.name
        );
        self.window.set_title(&title);
    }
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
    /// Picture time minus clock time when last shown, in seconds.
    last_drift_s: f64,
    /// Times the picture had to jump ahead to rejoin the sound.
    catch_ups: u64,
    reported_gaps: u64,
}

impl Stats {
    fn shown(&mut self, ms: f64) {
        self.shown += 1;
        self.show_ms_sum += ms;
        self.show_ms_max = self.show_ms_max.max(ms);
    }

    fn drift(&mut self, seconds: f64) {
        self.last_drift_s = seconds;
    }

    fn report(&mut self, gaps: u64) {
        // One line per new gap: fpv-bench counts lines with this word.
        for n in self.reported_gaps + 1..=gaps {
            eprintln!("fpv: audio underrun #{n}");
        }
        self.reported_gaps = gaps;
        say(format_args!(
            "FPVBENCH stats shown={} drop_vo={} drop_dec=0 mistimed=0 delayed=0 avsync={:.4} \
             catch_ups={} show_ms_avg={:.2} show_ms_max={:.2}",
            self.shown,
            self.dropped,
            self.last_drift_s,
            self.catch_ups,
            self.show_ms_sum / self.shown.max(1) as f64,
            self.show_ms_max
        ));
    }
}

/// One scripted action (`--script`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Step {
    Key(u32),
    /// Left click at this fraction of the window's width and height.
    Click(f32, f32),
    /// Two quick clicks in the middle of the picture.
    DoubleClick,
    /// Save a screenshot to the `--screenshot` path.
    Shot,
}

/// Parse `--script "1.5:right 3:space 6:q"` into (seconds, action) pairs
/// sorted by time. Besides key names: `click@X,Y` (fractions of the
/// window), `dblclick`, `shot`.
pub fn parse_script(text: &str) -> Result<Vec<(f64, Step)>, String> {
    let mut script = Vec::new();
    for word in text.split_whitespace() {
        let bad = || format!("bad script step {word:?}, expected SECONDS:ACTION");
        let (at, action) = word.split_once(':').ok_or_else(bad)?;
        let step = match action {
            "space" => Step::Key(keys::SPACE),
            "left" => Step::Key(keys::LEFT),
            "right" => Step::Key(keys::RIGHT),
            "up" => Step::Key(keys::UP),
            "down" => Step::Key(keys::DOWN),
            "esc" => Step::Key(keys::ESC),
            "q" => Step::Key(keys::Q),
            "f" => Step::Key(keys::F),
            "m" => Step::Key(keys::M),
            "n" => Step::Key(keys::N),
            "o" => Step::Key(keys::O),
            "p" => Step::Key(keys::P),
            "9" => Step::Key(keys::NUM_9),
            "0" => Step::Key(keys::NUM_0),
            "dblclick" => Step::DoubleClick,
            "shot" => Step::Shot,
            other => {
                let (x, y) = other
                    .strip_prefix("click@")
                    .and_then(|xy| xy.split_once(','))
                    .ok_or_else(bad)?;
                Step::Click(x.parse().map_err(|_| bad())?, y.parse().map_err(|_| bad())?)
            }
        };
        script.push((at.parse::<f64>().map_err(|_| bad())?, step));
    }
    script.sort_by(|a, b| a.0.total_cmp(&b.0));
    Ok(script)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_is_parsed_and_sorted_by_time() {
        let script = parse_script("3:space 1.5:right 6:q").unwrap();
        assert_eq!(
            script,
            [
                (1.5, Step::Key(keys::RIGHT)),
                (3.0, Step::Key(keys::SPACE)),
                (6.0, Step::Key(keys::Q))
            ]
        );
    }

    #[test]
    fn script_understands_mouse_and_screenshot_steps() {
        let script = parse_script("1:click@0.5,0.97 2:dblclick 3:shot").unwrap();
        assert_eq!(
            script,
            [
                (1.0, Step::Click(0.5, 0.97)),
                (2.0, Step::DoubleClick),
                (3.0, Step::Shot)
            ]
        );
        assert!(parse_script("1:click@half,0").is_err());
    }

    #[test]
    fn script_errors_name_the_bad_step() {
        assert!(parse_script("1:jump").unwrap_err().contains("1:jump"));
        assert!(parse_script("soon:q").is_err());
        assert!(parse_script("q").is_err());
    }
}
