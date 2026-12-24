//! Open a media file and pull decoded video pictures out of it, one by one.
//!
//! This crate is a thin, safe layer over FFmpeg. It does no threading of its
//! own and knows nothing about clocks or screens: callers decide when to ask
//! for the next picture. See `docs/how-it-works/decode.md`.

mod audio;

pub use audio::{AudioChunk, AudioReader, OUT_CHANNELS, OUT_RATE};

use ffmpeg_next as ffmpeg;
use ffmpeg_next::codec::threading;
use std::fmt;
use std::path::Path;

#[derive(Debug)]
pub struct Error(String);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Error {}

impl From<ffmpeg::Error> for Error {
    fn from(e: ffmpeg::Error) -> Self {
        Error(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// What the video stream of a file looks like.
#[derive(Debug, Clone, PartialEq)]
pub struct VideoInfo {
    /// Compression format, e.g. "av1".
    pub codec: String,
    /// The FFmpeg decoder that was picked for it, e.g. "libdav1d".
    pub decoder: String,
    pub width: u32,
    pub height: u32,
    /// Average frames per second (0 if the file does not say).
    pub fps: f64,
    /// Length in seconds (0 if the file does not say).
    pub duration_s: f64,
}

/// One decoded picture.
pub struct Frame {
    inner: ffmpeg::frame::Video,
    pts_s: Option<f64>,
}

impl Frame {
    /// When this picture should be shown, in seconds from the file's start.
    pub fn pts_s(&self) -> Option<f64> {
        self.pts_s
    }
    pub fn width(&self) -> u32 {
        self.inner.width()
    }
    pub fn height(&self) -> u32 {
        self.inner.height()
    }

    /// How the pixels are laid out in memory.
    pub fn layout(&self) -> Layout {
        use ffmpeg::format::Pixel;
        match self.inner.format() {
            // YUVJ420P is the same layout, marked as full range.
            Pixel::YUV420P | Pixel::YUVJ420P => Layout::Yuv420p8,
            other => Layout::Other(format!("{other:?}")),
        }
    }

    /// Plane `index` (0 = Y, 1 = U, 2 = V for `Layout::Yuv420p8`).
    pub fn plane(&self, index: usize) -> PlaneRef<'_> {
        PlaneRef {
            data: self.inner.data(index),
            stride: self.inner.stride(index),
            width: self.inner.plane_width(index),
            height: self.inner.plane_height(index),
        }
    }

    /// Which YUV standard the file declares, if any.
    pub fn color_space(&self) -> ColorSpace {
        use ffmpeg::color::Space;
        match self.inner.color_space() {
            Space::BT709 => ColorSpace::Bt709,
            Space::BT470BG | Space::SMPTE170M => ColorSpace::Bt601,
            _ => ColorSpace::Unknown,
        }
    }

    /// True if brightness uses the whole 0..255 range (rare for video).
    pub fn full_range(&self) -> bool {
        self.inner.color_range() == ffmpeg::color::Range::JPEG
            || self.inner.format() == ffmpeg::format::Pixel::YUVJ420P
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Layout {
    /// Three planes, one byte per sample, colour planes half size each way.
    Yuv420p8,
    /// Something we do not handle yet (the name is FFmpeg's).
    Other(String),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ColorSpace {
    Bt601,
    Bt709,
    Unknown,
}

/// A borrowed view of one plane. `stride` is bytes per row in memory, which
/// can exceed `width` because decoders pad rows.
pub struct PlaneRef<'a> {
    pub data: &'a [u8],
    pub stride: usize,
    pub width: u32,
    pub height: u32,
}

pub struct VideoReader {
    input: ffmpeg::format::context::Input,
    decoder: ffmpeg::decoder::Video,
    stream_index: usize,
    /// Seconds per timestamp unit of our stream.
    time_base: f64,
    info: VideoInfo,
    /// True once the file ran out and the decoder was told so.
    draining: bool,
}

/// One-time FFmpeg setup. FFmpeg prints warnings about harmless quirks in
/// files straight to the terminal; keep only real errors.
pub(crate) fn init() -> std::result::Result<(), ffmpeg::Error> {
    ffmpeg::init()?;
    ffmpeg::util::log::set_level(ffmpeg::util::log::Level::Error);
    Ok(())
}

pub(crate) fn ratio(r: ffmpeg::Rational) -> f64 {
    if r.denominator() == 0 {
        0.0
    } else {
        f64::from(r)
    }
}

impl VideoReader {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let named = |e: ffmpeg::Error| Error(format!("{}: {e}", path.display()));
        crate::init().map_err(named)?;

        let input = ffmpeg::format::input(path).map_err(named)?;
        let stream = input
            .streams()
            .best(ffmpeg::media::Type::Video)
            .ok_or_else(|| Error(format!("{}: no video stream", path.display())))?;
        let stream_index = stream.index();
        let time_base = ratio(stream.time_base());
        let fps = ratio(stream.avg_frame_rate());

        let mut context =
            ffmpeg::codec::Context::from_parameters(stream.parameters()).map_err(named)?;
        // Use every CPU thread. "Frame" threading decodes several pictures at
        // once; count 0 lets FFmpeg pick the thread count from the machine.
        context.set_threading(threading::Config {
            kind: threading::Type::Frame,
            count: 0,
        });
        let codec = context.id().name().to_string();
        let decoder = context.decoder().video().map_err(named)?;

        let info = VideoInfo {
            codec,
            decoder: decoder
                .codec()
                .map(|c| c.name().to_string())
                .unwrap_or_default(),
            width: decoder.width(),
            height: decoder.height(),
            fps,
            duration_s: (input.duration().max(0) as f64) / f64::from(ffmpeg::ffi::AV_TIME_BASE),
        };
        Ok(Self {
            input,
            decoder,
            stream_index,
            time_base,
            info,
            draining: false,
        })
    }

    pub fn info(&self) -> &VideoInfo {
        &self.info
    }

    /// The next picture in display order, or `None` at the end of the file.
    ///
    /// FFmpeg decoding is a two-step conversation: we *send* compressed
    /// packets in and *receive* pictures out. One packet may give zero, one
    /// or several pictures, so we loop: try to receive; if the decoder says
    /// "feed me" (EAGAIN), send the next packet and try again.
    pub fn next_frame(&mut self) -> Result<Option<Frame>> {
        loop {
            let mut picture = ffmpeg::frame::Video::empty();
            match self.decoder.receive_frame(&mut picture) {
                Ok(()) => {
                    let pts_s = picture.timestamp().map(|t| t as f64 * self.time_base);
                    return Ok(Some(Frame {
                        inner: picture,
                        pts_s,
                    }));
                }
                Err(ffmpeg::Error::Eof) => return Ok(None),
                Err(ffmpeg::Error::Other { errno }) if errno == ffmpeg::error::EAGAIN => {}
                Err(e) => return Err(e.into()),
            }
            self.feed()?;
        }
    }

    /// Send the next packet of our stream to the decoder, or tell it the
    /// file has ended so it hands out the pictures it is still holding.
    fn feed(&mut self) -> Result<()> {
        loop {
            let mut packet = ffmpeg::Packet::empty();
            match packet.read(&mut self.input) {
                Ok(()) if packet.stream() == self.stream_index => {
                    return Ok(self.decoder.send_packet(&packet)?);
                }
                Ok(()) => {} // audio or subtitles: not ours, skip
                Err(ffmpeg::Error::Eof) => {
                    if !self.draining {
                        self.draining = true;
                        self.decoder.send_eof()?;
                    }
                    return Ok(());
                }
                Err(e) => return Err(e.into()),
            }
        }
    }

    /// Jump to a keyframe near `seconds`: the last one at or before it
    /// (`SeekTo::Before`) or the first one at or after it (`SeekTo::After`).
    ///
    /// A keyframe is a picture stored whole; the ones between are stored as
    /// changes from earlier pictures, so decoding can only start at a
    /// keyframe. `After` exists for "skip forward": with `Before`, a small
    /// forward skip could land on the keyframe we already passed and go nowhere.
    pub fn seek(&mut self, seconds: f64, to: SeekTo) -> Result<()> {
        seek_input(&mut self.input, seconds, to)?;
        // Throw away pictures the decoder still holds from the old position.
        self.decoder.flush();
        self.draining = false;
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SeekTo {
    Before,
    After,
}

pub(crate) fn seek_input(
    input: &mut ffmpeg::format::context::Input,
    seconds: f64,
    to: SeekTo,
) -> Result<()> {
    let target = (seconds.max(0.0) * f64::from(ffmpeg::ffi::AV_TIME_BASE)) as i64;
    // FFmpeg takes an allowed range around the target and picks a keyframe in it.
    match to {
        SeekTo::Before => input.seek(target, ..target)?,
        SeekTo::After => input.seek(target, target..)?,
    }
    Ok(())
}
