//! Open a media file and pull decoded video pictures out of it, one by one.
//!
//! This crate is a thin, safe layer over FFmpeg. It does no threading of its
//! own and knows nothing about clocks or screens: callers decide when to ask
//! for the next picture. See `docs/how-it-works/decode.md`.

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

fn ratio(r: ffmpeg::Rational) -> f64 {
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
        ffmpeg::init().map_err(named)?;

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

    /// Jump so that the next picture is the keyframe at or before `seconds`.
    ///
    /// A keyframe is a picture stored whole; the ones between are stored as
    /// changes from earlier pictures, so decoding can only start at a keyframe.
    pub fn seek(&mut self, seconds: f64) -> Result<()> {
        let target = (seconds.max(0.0) * f64::from(ffmpeg::ffi::AV_TIME_BASE)) as i64;
        // The range "anything up to target" makes FFmpeg pick the keyframe before it.
        self.input.seek(target, ..target)?;
        // Throw away pictures the decoder still holds from the old position.
        self.decoder.flush();
        self.draining = false;
        Ok(())
    }
}
