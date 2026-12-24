//! Frame pacing: given a picture's timestamp and the current time, should we
//! show it now, wait, or throw it away?
//!
//! All times are seconds as `f64`. "now" is any steadily increasing clock
//! reading the caller supplies (so tests can invent time).
//!
//! The pacer keeps an *anchor*: one pair (clock time, video time) that says
//! "at this moment on the clock, the video was at this timestamp". Every
//! other picture's due time follows from it:
//!
//! ```text
//! due = anchor_clock + (picture_time - anchor_video_time)
//! ```

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Action {
    /// Put it on screen now.
    Show,
    /// Too early: come back after this many seconds.
    Wait(f64),
    /// Too late and newer pictures are ready: skip it to catch up.
    Drop,
}

#[derive(Debug, Clone)]
pub struct Pacer {
    anchor: Option<(f64, f64)>,
    /// How late a picture may be and still be shown.
    late_limit_s: f64,
    /// Being later than this without a queue of newer pictures means the
    /// decoder cannot keep up at all; we stop chasing and re-anchor.
    resync_limit_s: f64,
}

impl Default for Pacer {
    fn default() -> Self {
        Self::new(0.040, 0.5)
    }
}

impl Pacer {
    pub fn new(late_limit_s: f64, resync_limit_s: f64) -> Self {
        Self {
            anchor: None,
            late_limit_s,
            resync_limit_s,
        }
    }

    /// Forget the anchor. Call after a seek: the next picture shows
    /// immediately and becomes the new reference point.
    pub fn reset(&mut self) {
        self.anchor = None;
    }

    /// `newer_ready`: is at least one later picture already decoded and
    /// waiting? Dropping only helps if there is something better to show.
    pub fn decide(&mut self, pts_s: f64, now_s: f64, newer_ready: bool) -> Action {
        let Some((anchor_clock, anchor_pts)) = self.anchor else {
            self.anchor = Some((now_s, pts_s));
            return Action::Show;
        };
        let due = anchor_clock + (pts_s - anchor_pts);
        let late_by = now_s - due;
        if late_by < 0.0 {
            return Action::Wait(-late_by);
        }
        if late_by <= self.late_limit_s {
            return Action::Show;
        }
        if newer_ready {
            return Action::Drop;
        }
        // Late, and nothing newer to jump to: showing a late picture beats
        // showing nothing. If we are hopelessly behind, accept the new pace
        // instead of dropping everything that follows.
        if late_by > self.resync_limit_s {
            self.anchor = Some((now_s, pts_s));
        }
        Action::Show
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pacer() -> Pacer {
        Pacer::new(0.040, 0.5)
    }

    #[test]
    fn first_picture_shows_immediately_whatever_its_timestamp() {
        assert_eq!(pacer().decide(123.4, 9.0, false), Action::Show);
    }

    #[test]
    fn early_picture_waits_exactly_until_due() {
        let mut p = pacer();
        p.decide(10.0, 100.0, false);
        // Video time 10.5 is due at clock 100.5; at 100.2 that is 0.3 away.
        match p.decide(10.5, 100.2, false) {
            Action::Wait(s) => assert!((s - 0.3).abs() < 1e-9),
            other => panic!("expected Wait, got {other:?}"),
        }
    }

    #[test]
    fn on_time_and_slightly_late_pictures_show() {
        let mut p = pacer();
        p.decide(0.0, 0.0, false);
        assert_eq!(p.decide(1.0, 1.0, true), Action::Show);
        assert_eq!(p.decide(2.0, 2.030, true), Action::Show);
    }

    #[test]
    fn late_picture_drops_only_if_a_newer_one_is_ready() {
        let mut p = pacer();
        p.decide(0.0, 0.0, false);
        assert_eq!(p.decide(1.0, 1.1, true), Action::Drop);
        assert_eq!(p.decide(1.0, 1.1, false), Action::Show);
    }

    #[test]
    fn dropping_does_not_move_the_anchor() {
        let mut p = pacer();
        p.decide(0.0, 0.0, false);
        p.decide(1.0, 1.2, true); // dropped
        assert_eq!(p.decide(2.0, 2.0, false), Action::Show);
    }

    #[test]
    fn hopelessly_late_without_backlog_re_anchors() {
        let mut p = pacer();
        p.decide(0.0, 0.0, false);
        // One second late, nothing newer: show, and take this as the new pace.
        assert_eq!(p.decide(1.0, 2.0, false), Action::Show);
        // The next picture (1/30 s later in video) is now due 1/30 s later
        // on the clock, not already a second overdue.
        assert!(matches!(
            p.decide(1.0 + 1.0 / 30.0, 2.0, true),
            Action::Wait(_)
        ));
    }

    #[test]
    fn reset_makes_the_next_picture_a_fresh_start() {
        let mut p = pacer();
        p.decide(0.0, 0.0, false);
        p.reset();
        assert_eq!(p.decide(500.0, 3.0, true), Action::Show);
        assert_eq!(p.decide(500.5, 3.5, true), Action::Show);
    }
}
