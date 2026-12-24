//! Sound output through PipeWire, and the audio clock that video follows.
//!
//! Three threads touch sound:
//!
//! ```text
//! feeder thread ──▶ ring buffer ──▶ PipeWire callback ──▶ speakers
//!  (decodes, owns `Writer`)   (real-time thread, must never wait)
//!
//! main thread: reads the clock, sets volume / pause   (owns `Output`)
//! ```
//!
//! The callback runs on a real-time thread every ~20 ms and must return
//! quickly, every time, or the sound cuts out. So it never locks, never
//! allocates and never waits: it only copies samples out of a lock-free
//! ring buffer and updates a few atomic numbers. If the ring is empty it
//! plays silence and carries on. See `docs/how-it-works/audio.md`.

use fpv_core::clock::{audio_position, AudioSnapshot};
use pipewire as pw;
use pw::spa;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed, Ordering::SeqCst};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

pub const RATE: u32 = 48_000;
pub const CHANNELS: usize = 2;
/// The ring holds one second of sound: enough to ride out a slow moment in
/// decoding, small enough that memory and seek cost stay negligible.
const RING_SAMPLES: usize = RATE as usize * CHANNELS;
/// Clock value meaning "no valid position right now" (starting or seeking).
const NO_EPOCH: u64 = u64::MAX;

/// Numbers shared between the three threads. All atomics: no locks.
struct Shared {
    started: Instant,
    volume_bits: AtomicU32,
    paused: AtomicBool,
    /// The feeder has no more sound to give (end of file).
    ended: AtomicBool,
    /// The feeder raises `flush_request`; the callback empties the ring and
    /// copies the number to `flush_ack`.
    flush_request: AtomicU64,
    flush_ack: AtomicU64,
    /// Which seek generation the clock belongs to (`NO_EPOCH` = none).
    epoch: AtomicU64,
    base_bits: AtomicU64,
    /// Odd while the callback is updating the four fields below, so a
    /// reader can tell it caught them half-written and try again.
    seq: AtomicU64,
    frames_before: AtomicU64,
    frames_given: AtomicU64,
    callback_ns: AtomicU64,
    delay_ns: AtomicU64,
    /// Times the ring ran dry mid-playback: an audible gap.
    gaps: AtomicU64,
}

/// Main-thread handle: clock, volume, pause. Dropping it stops the sound.
pub struct Output {
    shared: Arc<Shared>,
    quit: pw::channel::Sender<()>,
    thread: Option<thread::JoinHandle<()>>,
}

/// Feeder-thread handle: push samples in.
pub struct Writer {
    producer: rtrb::Producer<f32>,
    shared: Arc<Shared>,
}

/// Connect to PipeWire and start a (silent, for now) stream.
pub fn open() -> Result<(Output, Writer), String> {
    let (producer, consumer) = rtrb::RingBuffer::new(RING_SAMPLES);
    let shared = Arc::new(Shared {
        started: Instant::now(),
        volume_bits: AtomicU32::new(1f32.to_bits()),
        paused: AtomicBool::new(false),
        ended: AtomicBool::new(false),
        flush_request: AtomicU64::new(0),
        flush_ack: AtomicU64::new(0),
        epoch: AtomicU64::new(NO_EPOCH),
        base_bits: AtomicU64::new(0),
        seq: AtomicU64::new(0),
        frames_before: AtomicU64::new(0),
        frames_given: AtomicU64::new(0),
        callback_ns: AtomicU64::new(0),
        delay_ns: AtomicU64::new(0),
        gaps: AtomicU64::new(0),
    });
    let (quit, quit_rx) = pw::channel::channel::<()>();
    let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
    let for_thread = shared.clone();
    // PipeWire objects must live and die on one thread, so everything
    // PipeWire happens inside this one.
    let thread = thread::Builder::new()
        .name("audio-out".into())
        .spawn(move || {
            if let Err(e) = run_stream(for_thread, consumer, quit_rx, &ready_tx) {
                let _ = ready_tx.send(Err(e.to_string()));
            }
        })
        .map_err(|e| e.to_string())?;
    match ready_rx.recv_timeout(Duration::from_secs(3)) {
        Ok(Ok(())) => Ok((
            Output {
                shared: shared.clone(),
                quit,
                thread: Some(thread),
            },
            Writer { producer, shared },
        )),
        Ok(Err(e)) => Err(e),
        Err(_) => Err("PipeWire did not answer".into()),
    }
}

impl Output {
    /// 0.0 = silent, 1.0 = as recorded.
    pub fn set_volume(&self, volume: f32) {
        self.shared.volume_bits.store(volume.to_bits(), Relaxed);
    }

    pub fn set_paused(&self, paused: bool) {
        self.shared.paused.store(paused, Relaxed);
    }

    /// Media time of the sound leaving the speakers now, or `None` while
    /// the sound for seek generation `epoch` has not started yet.
    pub fn position(&self, epoch: u64) -> Option<f64> {
        let s = &self.shared;
        for _ in 0..100 {
            if s.epoch.load(SeqCst) != epoch {
                return None;
            }
            let seq = s.seq.load(SeqCst);
            let snapshot = AudioSnapshot {
                base_s: f64::from_bits(s.base_bits.load(SeqCst)),
                frames_before: s.frames_before.load(SeqCst),
                frames_given: s.frames_given.load(SeqCst),
                rate: RATE,
                since_callback_s: (s.started.elapsed().as_nanos() as u64)
                    .saturating_sub(s.callback_ns.load(SeqCst))
                    as f64
                    / 1e9,
                delay_s: s.delay_ns.load(SeqCst) as f64 / 1e9,
            };
            // Unchanged and even: nothing was written while we read.
            if seq % 2 == 0 && s.seq.load(SeqCst) == seq && s.epoch.load(SeqCst) == epoch {
                return Some(audio_position(snapshot));
            }
            std::hint::spin_loop();
        }
        None
    }

    /// Raw clock state as text, for `fpv --debug`.
    pub fn debug(&self) -> String {
        let s = &self.shared;
        format!(
            "epoch={} played={} given={} since_cb_ms={} flush={}/{} ended={}",
            s.epoch.load(Relaxed) as i64,
            s.frames_before.load(Relaxed),
            s.frames_given.load(Relaxed),
            (s.started.elapsed().as_nanos() as u64).saturating_sub(s.callback_ns.load(Relaxed))
                / 1_000_000,
            s.flush_ack.load(Relaxed),
            s.flush_request.load(Relaxed),
            s.ended.load(Relaxed),
        )
    }

    /// How many audible gaps (ring ran dry) since the start.
    pub fn gaps(&self) -> u64 {
        self.shared.gaps.load(Relaxed)
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        let _ = self.quit.send(());
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Writer {
    /// How many samples fit right now.
    pub fn free(&self) -> usize {
        self.producer.slots()
    }

    /// Queue samples (interleaved stereo). Returns how many were taken;
    /// the rest did not fit and should be offered again later.
    pub fn push(&mut self, samples: &[f32]) -> usize {
        let n = samples.len().min(self.producer.slots());
        for &s in &samples[..n] {
            // Cannot fail: we just checked there is room and we are the
            // only thread that adds.
            let _ = self.producer.push(s);
        }
        n
    }

    /// Throw away everything queued and start a new stretch of sound whose
    /// first sample (pushed next) is at media time `base_s`. Used at start
    /// and after every seek. Returns false if the sound system is not
    /// responding.
    pub fn restart(&mut self, epoch: u64, base_s: f64) -> bool {
        let s = &self.shared;
        s.epoch.store(NO_EPOCH, SeqCst);
        let request = s.flush_request.fetch_add(1, SeqCst) + 1;
        // Only the callback may remove from the ring, so ask it to and wait.
        let deadline = Instant::now() + Duration::from_millis(500);
        while s.flush_ack.load(SeqCst) != request {
            if Instant::now() > deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(1));
        }
        s.ended.store(false, SeqCst);
        s.base_bits.store(base_s.to_bits(), SeqCst);
        s.epoch.store(epoch, SeqCst);
        true
    }

    /// Say that no more sound is coming, so the clock keeps running on
    /// silence and the picture can play on to its own end.
    pub fn end(&self) {
        self.shared.ended.store(true, SeqCst);
    }
}

/// What the real-time callback owns.
struct Callback {
    consumer: rtrb::Consumer<f32>,
    shared: Arc<Shared>,
    /// Sample frames delivered since the last restart.
    played: u64,
    /// True while the ring is dry, to count each gap once.
    starved: bool,
}

impl Callback {
    /// Fill `out` (interleaved little-endian f32) and update the clock.
    /// Returns nothing; unfilled space is silence.
    fn fill(&mut self, out: &mut [u8], delay_ns: u64) {
        let s = &self.shared;
        let frames = out.len() / (CHANNELS * 4);
        let mut given = 0u64;

        let request = s.flush_request.load(SeqCst);
        if s.flush_ack.load(SeqCst) != request {
            while self.consumer.pop().is_ok() {}
            self.played = 0;
            self.starved = false;
            out.fill(0);
        } else if s.paused.load(Relaxed) {
            out.fill(0);
        } else {
            let volume = f32::from_bits(s.volume_bits.load(Relaxed));
            let have = self.consumer.slots() / CHANNELS;
            let take = have.min(frames);
            let (sound, silence) = out.split_at_mut(take * CHANNELS * 4);
            for bytes in sound.chunks_exact_mut(4) {
                let sample = self.consumer.pop().unwrap_or(0.0) * volume;
                bytes.copy_from_slice(&sample.to_le_bytes());
            }
            silence.fill(0);
            given = take as u64;
            if take < frames {
                if s.ended.load(Relaxed) {
                    // End of the file's sound: count the silence as played
                    // so the clock keeps moving for the remaining picture.
                    given = frames as u64;
                } else if self.played > 0 && !self.starved {
                    self.starved = true;
                    s.gaps.fetch_add(1, Relaxed);
                }
            } else {
                self.starved = false;
            }
        }

        s.seq.fetch_add(1, SeqCst);
        s.frames_before.store(self.played, SeqCst);
        s.frames_given.store(given, SeqCst);
        s.callback_ns
            .store(s.started.elapsed().as_nanos() as u64, SeqCst);
        s.delay_ns.store(delay_ns, SeqCst);
        s.seq.fetch_add(1, SeqCst);
        self.played += given;
        // Acknowledge a flush only after the clock fields are reset.
        s.flush_ack.store(request, SeqCst);
    }
}

fn run_stream(
    shared: Arc<Shared>,
    consumer: rtrb::Consumer<f32>,
    quit_rx: pw::channel::Receiver<()>,
    ready: &mpsc::Sender<Result<(), String>>,
) -> Result<(), pw::Error> {
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&mainloop, None)?;
    let core = context.connect_rc(None)?;
    let stream = pw::stream::StreamBox::new(
        &core,
        "fpv",
        pw::properties::properties! {
            *pw::keys::MEDIA_TYPE => "Audio",
            *pw::keys::MEDIA_CATEGORY => "Playback",
            *pw::keys::MEDIA_ROLE => "Movie",
            *pw::keys::APP_NAME => "fpv",
            // Ask for ~21 ms blocks: small enough for tight sync, large
            // enough not to stress a busy CPU.
            *pw::keys::NODE_LATENCY => "1024/48000",
        },
    )?;

    let callback = Callback {
        consumer,
        shared,
        played: 0,
        starved: false,
    };
    let _listener = stream
        .add_local_listener_with_user_data(callback)
        .process(|stream, callback| {
            let Some(mut buffer) = stream.dequeue_buffer() else {
                return;
            };
            // How long until samples handed over now are heard.
            let delay_ns = stream.time().map_or(0, |t| {
                let rate = t.rate();
                if rate.denom == 0 {
                    0
                } else {
                    (t.delay().max(0) as u64)
                        .saturating_mul(1_000_000_000)
                        .saturating_mul(u64::from(rate.num))
                        / u64::from(rate.denom)
                }
            });
            let wanted = buffer.requested() as usize;
            let stride = CHANNELS * 4;
            let data = &mut buffer.datas_mut()[0];
            let mut frames = 0;
            if let Some(bytes) = data.data() {
                frames = bytes.len() / stride;
                // PipeWire says how much it wants; filling the whole
                // buffer instead would add needless delay.
                if wanted > 0 {
                    frames = frames.min(wanted);
                }
                callback.fill(&mut bytes[..frames * stride], delay_ns);
            }
            let chunk = data.chunk_mut();
            *chunk.offset_mut() = 0;
            *chunk.stride_mut() = stride as _;
            *chunk.size_mut() = (frames * stride) as _;
        })
        .register()?;

    // Describe our format: 48 kHz, stereo, 32-bit float. PipeWire converts
    // to whatever the device needs.
    let mut info = spa::param::audio::AudioInfoRaw::new();
    info.set_format(spa::param::audio::AudioFormat::F32LE);
    info.set_rate(RATE);
    info.set_channels(CHANNELS as u32);
    let mut position = [0; spa::param::audio::MAX_CHANNELS];
    position[0] = spa::sys::SPA_AUDIO_CHANNEL_FL;
    position[1] = spa::sys::SPA_AUDIO_CHANNEL_FR;
    info.set_position(position);
    let format = spa::pod::serialize::PodSerializer::serialize(
        std::io::Cursor::new(Vec::new()),
        &spa::pod::Value::Object(spa::pod::Object {
            type_: spa::sys::SPA_TYPE_OBJECT_Format,
            id: spa::sys::SPA_PARAM_EnumFormat,
            properties: info.into(),
        }),
    )
    .map_err(|_| pw::Error::CreationFailed)?
    .0
    .into_inner();
    let mut params = [spa::pod::Pod::from_bytes(&format).ok_or(pw::Error::CreationFailed)?];
    stream.connect(
        spa::utils::Direction::Output,
        None,
        pw::stream::StreamFlags::AUTOCONNECT
            | pw::stream::StreamFlags::MAP_BUFFERS
            | pw::stream::StreamFlags::RT_PROCESS,
        &mut params,
    )?;

    // A message on the quit channel (sent when `Output` is dropped) stops the loop.
    let loop_for_quit = mainloop.clone();
    let _quit = quit_rx.attach(mainloop.loop_(), move |()| loop_for_quit.quit());
    let _ = ready.send(Ok(()));
    mainloop.run();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair() -> (Callback, Writer, Arc<Shared>) {
        let (producer, consumer) = rtrb::RingBuffer::new(RING_SAMPLES);
        let shared = Arc::new(Shared {
            started: Instant::now(),
            volume_bits: AtomicU32::new(1f32.to_bits()),
            paused: AtomicBool::new(false),
            ended: AtomicBool::new(false),
            flush_request: AtomicU64::new(0),
            flush_ack: AtomicU64::new(0),
            epoch: AtomicU64::new(0),
            base_bits: AtomicU64::new(0),
            seq: AtomicU64::new(0),
            frames_before: AtomicU64::new(0),
            frames_given: AtomicU64::new(0),
            callback_ns: AtomicU64::new(0),
            delay_ns: AtomicU64::new(0),
            gaps: AtomicU64::new(0),
        });
        let callback = Callback {
            consumer,
            shared: shared.clone(),
            played: 0,
            starved: false,
        };
        let writer = Writer {
            producer,
            shared: shared.clone(),
        };
        (callback, writer, shared)
    }

    fn floats(bytes: &[u8]) -> Vec<f32> {
        bytes
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .collect()
    }

    #[test]
    fn callback_copies_samples_applies_volume_and_pads_with_silence() {
        let (mut cb, mut writer, shared) = pair();
        shared.volume_bits.store(0.5f32.to_bits(), Relaxed);
        assert_eq!(writer.push(&[0.2, -0.2, 0.4, -0.4]), 4);
        let mut out = [0xffu8; 4 * 8]; // room for 4 frames, only 2 queued
        cb.fill(&mut out, 0);
        assert_eq!(floats(&out), [0.1, -0.1, 0.2, -0.2, 0.0, 0.0, 0.0, 0.0]);
        assert_eq!(shared.frames_given.load(Relaxed), 2);
        assert_eq!(cb.played, 2);
    }

    #[test]
    fn running_dry_mid_playback_counts_one_gap_per_dry_spell() {
        let (mut cb, mut writer, shared) = pair();
        let mut out = [0u8; 16];
        cb.fill(&mut out, 0); // nothing played yet: start-up, not a gap
        assert_eq!(shared.gaps.load(Relaxed), 0);
        writer.push(&[0.1; 4]);
        cb.fill(&mut out, 0);
        cb.fill(&mut out, 0); // dry
        cb.fill(&mut out, 0); // still the same dry spell
        assert_eq!(shared.gaps.load(Relaxed), 1);
        assert_eq!(
            shared.frames_given.load(Relaxed),
            0,
            "clock must stand still"
        );
    }

    #[test]
    fn pause_outputs_silence_without_consuming() {
        let (mut cb, mut writer, shared) = pair();
        writer.push(&[0.3; 4]);
        shared.paused.store(true, Relaxed);
        let mut out = [0xffu8; 16];
        cb.fill(&mut out, 0);
        assert_eq!(floats(&out), [0.0; 4]);
        assert_eq!(cb.consumer.slots(), 4);
        assert_eq!(shared.gaps.load(Relaxed), 0);
    }

    #[test]
    fn after_the_end_silence_still_advances_the_clock() {
        let (mut cb, writer, shared) = pair();
        writer.end();
        let mut out = [0u8; 16];
        cb.fill(&mut out, 0);
        assert_eq!(shared.frames_given.load(Relaxed), 2);
        assert_eq!(shared.gaps.load(Relaxed), 0);
    }

    #[test]
    fn restart_empties_the_ring_and_rebases_the_clock() {
        let (mut cb, mut writer, shared) = pair();
        writer.push(&[0.5; 400]);
        let mut out = [0u8; 16];
        cb.fill(&mut out, 0);
        // The callback runs on another thread in real life; here, a helper
        // thread plays its part while `restart` waits for the flush.
        let helper = thread::spawn(move || {
            let mut out = [0u8; 16];
            for _ in 0..200 {
                cb.fill(&mut out, 0);
                thread::sleep(Duration::from_millis(1));
            }
            cb
        });
        assert!(writer.restart(7, 120.0));
        let cb = helper.join().unwrap();
        assert_eq!(cb.consumer.slots(), 0);
        assert_eq!(shared.epoch.load(Relaxed), 7);
        assert_eq!(f64::from_bits(shared.base_bits.load(Relaxed)), 120.0);
        assert_eq!(cb.played, 0);
    }
}
