//! Put decoded pictures on screen.
//!
//! - `color`: pure maths (YUV→RGB matrix, letterboxing). Unit-tested.
//! - `window`: the Wayland window and its input events.
//! - `gl`: the GPU side: upload three planes, one small shader, draw.
//!
//! See `docs/how-it-works/present.md`.

pub mod color;
mod gl;
mod window;

pub use window::{keys, Event, Window};

/// A filled rectangle drawn on top of the video, in window pixels with the
/// origin at the top-left corner. Everything in the on-screen controls
/// (bars, icons, even the digits) is made of these.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// Red, green, blue, opacity; each 0.0 to 1.0.
    pub color: [f32; 4],
}

/// One plane of a picture: a grid of bytes. `stride` is the number of bytes
/// from the start of one row to the start of the next, which may be more
/// than `width` (decoders pad rows for speed).
pub struct Plane<'a> {
    pub data: &'a [u8],
    pub stride: usize,
    pub width: u32,
    pub height: u32,
}

/// A picture in 8-bit planar YUV 4:2:0: a full-size brightness plane (Y) and
/// two half-size colour planes (U, V). This is what AV1, VP9 and H.264
/// decoders normally produce.
pub struct Picture<'a> {
    pub planes: [Plane<'a>; 3],
    pub matrix: color::Matrix,
    pub full_range: bool,
}

#[derive(Debug)]
pub struct Error(pub String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Error {}

pub(crate) fn err<E: std::fmt::Display>(what: &'static str) -> impl FnOnce(E) -> Error {
    move |e| Error(format!("{what}: {e}"))
}
