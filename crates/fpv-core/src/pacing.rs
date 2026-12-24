//! Frame pacing: given a picture's timestamp and the master clock, should we
//! show it now, wait, or throw it away?
//!
//! The *master clock* answers "where in the video are we right now, in
//! seconds?". With sound, it is the position of the audio being heard
//! (`clock::audio_position`): the ear notices audio glitches far more than
//! the eye notices a dropped picture, so audio leads and video follows.
//! Without sound it is a stopwatch (`clock::MediaClock`).

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Action {
    /// Put it on screen now.
    Show,
    /// Too early: come back after this many seconds.
    Wait(f64),
    /// Too late and newer pictures are ready: skip it to catch up.
    Drop,
}

/// How late a picture may be and still be shown when newer ones are waiting.
/// 40 ms is about where lip-sync errors start to be noticeable.
pub const LATE_LIMIT_S: f64 = 0.040;

/// `pts_s`: when the picture belongs, `master_s`: where playback is now.
/// `newer_ready`: is a later picture already decoded and waiting? Dropping
/// only helps if there is something better to show; otherwise a late
/// picture beats a frozen one.
pub fn decide(pts_s: f64, master_s: f64, newer_ready: bool) -> Action {
    let late_by = master_s - pts_s;
    if late_by < 0.0 {
        Action::Wait(-late_by)
    } else if late_by > LATE_LIMIT_S && newer_ready {
        Action::Drop
    } else {
        Action::Show
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn early_picture_waits_exactly_until_due() {
        match decide(10.5, 10.2, false) {
            Action::Wait(s) => assert!((s - 0.3).abs() < 1e-9),
            other => panic!("expected Wait, got {other:?}"),
        }
    }

    #[test]
    fn on_time_and_slightly_late_pictures_show() {
        assert_eq!(decide(1.0, 1.0, true), Action::Show);
        assert_eq!(decide(2.0, 2.030, true), Action::Show);
    }

    #[test]
    fn late_picture_drops_only_if_a_newer_one_is_ready() {
        assert_eq!(decide(1.0, 1.1, true), Action::Drop);
        assert_eq!(decide(1.0, 1.1, false), Action::Show);
    }
}
