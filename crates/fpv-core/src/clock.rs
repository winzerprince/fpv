//! Clocks: "where in the video are we right now?"

/// A stopwatch over media time, used when a file has no sound.
///
/// It remembers one pair (wall time, media time) and assumes media time
/// advances one second per second from there, unless paused. "Wall time" is
/// any steadily increasing reading the caller passes in, so tests can
/// invent time.
#[derive(Debug, Clone, PartialEq)]
pub struct MediaClock {
    anchor_wall: f64,
    anchor_media: f64,
    paused: bool,
}

impl MediaClock {
    pub fn new(wall_s: f64, media_s: f64) -> Self {
        Self {
            anchor_wall: wall_s,
            anchor_media: media_s,
            paused: false,
        }
    }

    pub fn now(&self, wall_s: f64) -> f64 {
        if self.paused {
            self.anchor_media
        } else {
            self.anchor_media + (wall_s - self.anchor_wall)
        }
    }

    /// Jump: "at this wall time, the video is at this position" (after a seek).
    pub fn set(&mut self, wall_s: f64, media_s: f64) {
        self.anchor_wall = wall_s;
        self.anchor_media = media_s;
    }

    pub fn set_paused(&mut self, wall_s: f64, paused: bool) {
        // Freeze (or restart from) the position we are at right now.
        let here = self.now(wall_s);
        self.set(wall_s, here);
        self.paused = paused;
    }

    pub fn paused(&self) -> bool {
        self.paused
    }
}

/// What the sound card callback last reported. See `audio_position`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AudioSnapshot {
    /// Media time of the very first sample handed to the sound system since
    /// the last (re)start.
    pub base_s: f64,
    /// Sample frames handed over *before* the latest callback.
    pub frames_before: u64,
    /// Sample frames handed over *in* the latest callback.
    pub frames_given: u64,
    /// Frames per second.
    pub rate: u32,
    /// Seconds since that callback ran.
    pub since_callback_s: f64,
    /// Seconds between handing a sample over and it leaving the speaker.
    pub delay_s: f64,
}

/// Media time of the sound leaving the speaker right now.
///
/// The sound system asks for samples in blocks, every ~20 ms. At the moment
/// of a callback, sample number `frames_before` is handed over and will be
/// heard `delay_s` later. Between callbacks we add the time that has passed,
/// but never more than the block we actually delivered: if the callbacks
/// stop, or we delivered nothing (underrun, pause), the clock stands still
/// and video waits instead of running ahead of the sound.
pub fn audio_position(s: AudioSnapshot) -> f64 {
    let rate = f64::from(s.rate.max(1));
    let given_s = s.frames_given as f64 / rate;
    s.base_s + s.frames_before as f64 / rate - s.delay_s + s.since_callback_s.clamp(0.0, given_s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_clock_runs_one_second_per_second() {
        let c = MediaClock::new(100.0, 30.0);
        assert_eq!(c.now(100.0), 30.0);
        assert_eq!(c.now(102.5), 32.5);
    }

    #[test]
    fn media_clock_pause_freezes_and_resume_continues_from_there() {
        let mut c = MediaClock::new(0.0, 0.0);
        c.set_paused(4.0, true);
        assert_eq!(c.now(9.0), 4.0);
        assert!(c.paused());
        c.set_paused(10.0, false);
        assert_eq!(c.now(11.0), 5.0);
    }

    #[test]
    fn media_clock_seek_jumps_and_keeps_pause_state() {
        let mut c = MediaClock::new(0.0, 0.0);
        c.set_paused(1.0, true);
        c.set(2.0, 600.0);
        assert_eq!(c.now(50.0), 600.0);
    }

    fn snap() -> AudioSnapshot {
        AudioSnapshot {
            base_s: 100.0,
            frames_before: 48_000,
            frames_given: 960, // a 20 ms block
            rate: 48_000,
            since_callback_s: 0.0,
            delay_s: 0.030,
        }
    }

    #[test]
    fn audio_position_is_base_plus_played_minus_delay() {
        assert!((audio_position(snap()) - 100.970).abs() < 1e-9);
    }

    #[test]
    fn audio_position_moves_smoothly_between_callbacks() {
        let s = AudioSnapshot {
            since_callback_s: 0.010,
            ..snap()
        };
        assert!((audio_position(s) - 100.980).abs() < 1e-9);
    }

    #[test]
    fn audio_position_never_runs_past_what_was_delivered() {
        // Callbacks stopped a second ago: only the 20 ms we gave count.
        let late = AudioSnapshot {
            since_callback_s: 1.0,
            ..snap()
        };
        assert!((audio_position(late) - 100.990).abs() < 1e-9);
        // Nothing delivered (pause or underrun): the clock stands still.
        let starved = AudioSnapshot {
            frames_given: 0,
            since_callback_s: 0.5,
            ..snap()
        };
        assert!((audio_position(starved) - 100.970).abs() < 1e-9);
    }
}
