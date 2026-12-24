//! The on-screen controls: a bar along the bottom of the window with a
//! play/pause button, the time, a seek bar and a volume bar.
//!
//! Everything here is plain arithmetic: given the window size and the
//! player's state, `draw` returns a list of coloured rectangles and `hit`
//! says what a mouse click landed on. The GPU side just draws rectangles
//! and knows nothing about controls, so all of this is unit-tested.
//!
//! There is no font library. The only text is the time, and its dozen
//! characters are tiny 5x7 dot patterns stored below, drawn as rectangles.

use fpv_present::Rect;

const BAR_HEIGHT: f32 = 48.0;
const PAD: f32 = 14.0;
const WHITE: [f32; 4] = [1.0, 1.0, 1.0, 0.95];
const DIM: [f32; 4] = [1.0, 1.0, 1.0, 0.30];
const BACKDROP: [f32; 4] = [0.0, 0.0, 0.0, 0.65];
/// Each font dot is drawn this many pixels wide and tall.
const DOT: f32 = 2.0;
/// Distance from the start of one character to the start of the next.
const ADVANCE: f32 = 6.0 * DOT;
const VOLUME_WIDTH: f32 = 70.0;
/// How far outside a bar a click still counts as on it.
const SLOP: f32 = 6.0;

/// When the controls are shown.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mode {
    /// On mouse movement or a key press, hidden again after a moment.
    Auto,
    Always,
    Off,
}

impl Mode {
    pub fn next(self) -> Self {
        match self {
            Mode::Auto => Mode::Always,
            Mode::Always => Mode::Off,
            Mode::Off => Mode::Auto,
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "auto" => Some(Mode::Auto),
            "always" => Some(Mode::Always),
            "off" => Some(Mode::Off),
            _ => None,
        }
    }
}

/// The player state the controls display.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    pub position_s: f64,
    pub duration_s: f64,
    pub paused: bool,
    /// 0.0 to 1.0.
    pub volume: f32,
    pub muted: bool,
}

/// What a click on the controls means.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Hit {
    PlayPause,
    /// Jump to this fraction (0.0 to 1.0) of the video.
    Seek(f64),
    /// Set the volume to this fraction.
    Volume(f32),
}

/// Where each part of the bar sits, left to right.
struct Layout {
    top: f32,
    middle: f32,
    text_x: f32,
    /// `None` when the window is too narrow to fit the time.
    text: Option<String>,
    seek: (f32, f32),
    volume: (f32, f32),
}

fn layout(window: (i32, i32), position_s: f64, duration_s: f64) -> Layout {
    let (w, h) = (window.0 as f32, window.1 as f32);
    let top = h - BAR_HEIGHT;
    let text_x = PAD + 24.0 + 12.0;
    let volume = (w - PAD - VOLUME_WIDTH, w - PAD);
    let seek_end = volume.0 - 16.0;
    let text = time_text(position_s, duration_s);
    let after_text = text_x + text.len() as f32 * ADVANCE + 10.0;
    // Keep at least a short seek bar; drop the time before the bar.
    let (text, seek_start) = if seek_end - after_text >= 60.0 {
        (Some(text), after_text)
    } else {
        (None, text_x)
    };
    Layout {
        top,
        middle: top + BAR_HEIGHT / 2.0,
        text_x,
        text,
        seek: (seek_start, seek_end.max(seek_start + 1.0)),
        volume,
    }
}

/// "12:34 / 45:00". The position is padded like the duration, so the text
/// keeps its width while playing and the seek bar does not shift.
pub fn time_text(position_s: f64, duration_s: f64) -> String {
    let total = duration_s.max(0.0) as u64;
    let one = |seconds: f64| {
        let s = (seconds.max(0.0) as u64).min(total.max(seconds as u64));
        if total >= 3600 {
            format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
        } else {
            let width = (total / 60).to_string().len();
            format!("{:0width$}:{:02}", s / 60, s % 60)
        }
    };
    format!("{} / {}", one(position_s), one(duration_s))
}

/// 5x7 dot patterns: seven rows, each the 5 low bits, left dot highest.
fn glyph(c: char) -> [u8; 7] {
    match c {
        '0' => [
            0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110,
        ],
        '1' => [
            0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        '2' => [
            0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0b01000, 0b11111,
        ],
        '3' => [
            0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110,
        ],
        '4' => [
            0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010,
        ],
        '5' => [
            0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110,
        ],
        '6' => [
            0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110,
        ],
        '7' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000,
        ],
        '8' => [
            0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110,
        ],
        '9' => [
            0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100,
        ],
        ':' => [
            0b00000, 0b00100, 0b00100, 0b00000, 0b00100, 0b00100, 0b00000,
        ],
        '/' => [
            0b00001, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b10000,
        ],
        _ => [0; 7], // space and anything unknown: blank
    }
}

fn rect(x: f32, y: f32, w: f32, h: f32, color: [f32; 4]) -> Rect {
    Rect { x, y, w, h, color }
}

/// The rectangles that make up the controls for this window and state.
pub fn draw(window: (i32, i32), view: &View) -> Vec<Rect> {
    let l = layout(window, view.position_s, view.duration_s);
    let mut out = vec![rect(0.0, l.top, window.0 as f32, BAR_HEIGHT, BACKDROP)];

    // Button: shows what a click will do. Paused: a "play" triangle, built
    // from thin vertical slices that get shorter to the right. Playing:
    // the two bars of "pause".
    if view.paused {
        for i in 0..12 {
            let half = 12.0 - i as f32;
            out.push(rect(
                PAD + 2.0 + i as f32 * 2.0,
                l.middle - half,
                2.0,
                half * 2.0,
                WHITE,
            ));
        }
    } else {
        out.push(rect(PAD + 3.0, l.middle - 11.0, 7.0, 22.0, WHITE));
        out.push(rect(PAD + 15.0, l.middle - 11.0, 7.0, 22.0, WHITE));
    }

    if let Some(text) = &l.text {
        for (n, c) in text.chars().enumerate() {
            let x = l.text_x + n as f32 * ADVANCE;
            for (row, bits) in glyph(c).into_iter().enumerate() {
                for col in 0..5 {
                    if bits & (0b10000 >> col) != 0 {
                        let y = l.middle - 3.5 * DOT + row as f32 * DOT;
                        out.push(rect(x + col as f32 * DOT, y, DOT, DOT, WHITE));
                    }
                }
            }
        }
    }

    // Seek bar: dim track, bright part for what has played, a small handle.
    // Whole pixels only, so the list changes (and forces a redraw) at most
    // once per pixel of progress.
    let (x0, x1) = l.seek;
    let fraction = if view.duration_s > 0.0 {
        (view.position_s / view.duration_s).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };
    let played = ((x1 - x0) * fraction).floor();
    out.push(rect(x0, l.middle - 2.0, x1 - x0, 4.0, DIM));
    out.push(rect(x0, l.middle - 2.0, played, 4.0, WHITE));
    out.push(rect(x0 + played - 2.0, l.middle - 7.0, 4.0, 14.0, WHITE));

    let (v0, v1) = l.volume;
    let level = if view.muted {
        0.0
    } else {
        view.volume.clamp(0.0, 1.0)
    };
    out.push(rect(v0, l.middle - 2.0, v1 - v0, 4.0, DIM));
    out.push(rect(
        v0,
        l.middle - 2.0,
        ((v1 - v0) * level).floor(),
        4.0,
        WHITE,
    ));
    out
}

/// What is under the mouse at (`x`, `y`), if anything.
pub fn hit(window: (i32, i32), view: &View, x: f32, y: f32) -> Option<Hit> {
    let l = layout(window, view.position_s, view.duration_s);
    if y < l.top {
        return None;
    }
    let along = |(start, end): (f32, f32)| ((x - start) / (end - start)).clamp(0.0, 1.0);
    let within = |(start, end): (f32, f32)| x >= start - SLOP && x <= end + SLOP;
    if x <= PAD + 24.0 + SLOP {
        Some(Hit::PlayPause)
    } else if within(l.seek) {
        Some(Hit::Seek(f64::from(along(l.seek))))
    } else if within(l.volume) {
        Some(Hit::Volume(along(l.volume)))
    } else {
        None
    }
}

/// Tells a double click from two separate clicks.
#[derive(Default)]
pub struct Clicks {
    last: Option<(f64, f32, f32)>,
}

impl Clicks {
    /// Report a click at time `now_s`. True if it completes a double click:
    /// a second click within 0.4 s and 10 pixels of the first.
    pub fn is_double(&mut self, now_s: f64, x: f32, y: f32) -> bool {
        let double = self.last.is_some_and(|(t, lx, ly)| {
            now_s - t <= 0.4 && (x - lx).abs() <= 10.0 && (y - ly).abs() <= 10.0
        });
        // After a double click start fresh, so a third click is not
        // another double.
        self.last = if double { None } else { Some((now_s, x, y)) };
        double
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: (i32, i32) = (1000, 600);

    fn view() -> View {
        View {
            position_s: 300.0,
            duration_s: 1200.0,
            paused: false,
            volume: 0.5,
            muted: false,
        }
    }

    #[test]
    fn time_text_pads_position_like_duration() {
        assert_eq!(time_text(65.0, 754.0), "01:05 / 12:34");
        assert_eq!(time_text(5.0, 59.0), "0:05 / 0:59");
        assert_eq!(time_text(3700.0, 7322.0), "1:01:40 / 2:02:02");
    }

    #[test]
    fn everything_drawn_stays_inside_the_bar() {
        for paused in [false, true] {
            let v = View { paused, ..view() };
            for r in draw(WINDOW, &v) {
                assert!(r.y >= 600.0 - BAR_HEIGHT && r.y + r.h <= 600.0, "{r:?}");
                assert!(r.x >= -2.0 && r.x + r.w <= 1000.0, "{r:?}");
            }
        }
    }

    #[test]
    fn played_part_of_seek_bar_grows_with_position() {
        let width_at = |position_s| {
            let v = View {
                position_s,
                ..view()
            };
            let l = layout(WINDOW, v.position_s, v.duration_s);
            draw(WINDOW, &v)
                .into_iter()
                .find(|r| r.x == l.seek.0 && r.color == WHITE)
                .map(|r| r.w)
                .unwrap()
        };
        let l = layout(WINDOW, 0.0, 1200.0);
        assert_eq!(width_at(0.0), 0.0);
        assert_eq!(width_at(1200.0), l.seek.1 - l.seek.0);
        assert!(width_at(300.0) < width_at(600.0));
    }

    #[test]
    fn clicks_above_the_bar_hit_nothing() {
        assert_eq!(hit(WINDOW, &view(), 500.0, 300.0), None);
    }

    #[test]
    fn clicking_the_button_toggles_play() {
        assert_eq!(hit(WINDOW, &view(), 25.0, 580.0), Some(Hit::PlayPause));
    }

    #[test]
    fn clicking_the_seek_bar_gives_the_fraction_under_the_mouse() {
        let l = layout(WINDOW, 300.0, 1200.0);
        let middle = (l.seek.0 + l.seek.1) / 2.0;
        match hit(WINDOW, &view(), middle, 580.0) {
            Some(Hit::Seek(f)) => assert!((f - 0.5).abs() < 0.01),
            other => panic!("{other:?}"),
        }
        assert_eq!(
            hit(WINDOW, &view(), l.seek.0 - 3.0, 580.0),
            Some(Hit::Seek(0.0))
        );
    }

    #[test]
    fn clicking_the_volume_bar_sets_volume() {
        match hit(WINDOW, &view(), 1000.0 - PAD, 580.0) {
            Some(Hit::Volume(v)) => assert!((v - 1.0).abs() < 0.01),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn narrow_window_drops_the_time_but_keeps_the_seek_bar() {
        let l = layout((260, 200), 0.0, 1200.0);
        assert!(l.text.is_none());
        assert!(l.seek.1 > l.seek.0);
    }

    #[test]
    fn double_click_needs_two_quick_clicks_close_together() {
        let mut c = Clicks::default();
        assert!(!c.is_double(1.0, 100.0, 100.0));
        assert!(c.is_double(1.3, 104.0, 98.0));
        // A third quick click starts over.
        assert!(!c.is_double(1.5, 104.0, 98.0));
        // Too slow.
        assert!(!c.is_double(3.0, 104.0, 98.0));
        // Too far apart.
        let mut c = Clicks::default();
        c.is_double(1.0, 100.0, 100.0);
        assert!(!c.is_double(1.2, 300.0, 100.0));
    }

    #[test]
    fn mode_cycles_and_parses() {
        assert_eq!(Mode::Auto.next().next().next(), Mode::Auto);
        assert_eq!(Mode::parse("always"), Some(Mode::Always));
        assert_eq!(Mode::parse("sometimes"), None);
    }

    #[test]
    fn every_time_character_has_a_shape() {
        for c in "0123456789:/".chars() {
            assert!(glyph(c).iter().any(|row| *row != 0), "{c}");
        }
        assert_eq!(glyph(' '), [0; 7]);
    }
}
