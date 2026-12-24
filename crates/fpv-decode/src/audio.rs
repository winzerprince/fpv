//! Pull decoded sound out of a file, already converted to the one format
//! the rest of fpv uses: 48 kHz, stereo, 32-bit floats, interleaved
//! (left, right, left, right, ...).
//!
//! Files come in many flavours (44.1 kHz, mono, 5.1, 16-bit integers...).
//! Converting here, once, means nothing downstream has to care.

use crate::{seek_input, Error, Result, SeekTo};
use ffmpeg_next as ffmpeg;
use ffmpeg_next::format::sample::{Sample, Type};
use ffmpeg_next::software::resampling;
use ffmpeg_next::ChannelLayout;
use std::path::Path;

pub const OUT_RATE: u32 = 48_000;
pub const OUT_CHANNELS: usize = 2;

/// A run of converted samples.
pub struct AudioChunk {
    /// Media time of the first sample, in seconds.
    pub pts_s: Option<f64>,
    /// Interleaved stereo; length is a multiple of 2.
    pub samples: Vec<f32>,
}

pub struct AudioReader {
    input: ffmpeg::format::context::Input,
    decoder: ffmpeg::decoder::Audio,
    /// Built when the first sound arrives, because only then is the source
    /// format known for certain.
    resampler: Option<resampling::Context>,
    stream_index: usize,
    time_base: f64,
    draining: bool,
}

impl AudioReader {
    /// `Ok(None)` if the file has no sound.
    pub fn open(path: impl AsRef<Path>) -> Result<Option<Self>> {
        let path = path.as_ref();
        let named = |e: ffmpeg::Error| Error(format!("{}: {e}", path.display()));
        ffmpeg::init().map_err(named)?;
        let input = ffmpeg::format::input(path).map_err(named)?;
        let Some(stream) = input.streams().best(ffmpeg::media::Type::Audio) else {
            return Ok(None);
        };
        let stream_index = stream.index();
        let time_base = crate::ratio(stream.time_base());
        let decoder = ffmpeg::codec::Context::from_parameters(stream.parameters())
            .map_err(named)?
            .decoder()
            .audio()
            .map_err(named)?;
        Ok(Some(Self {
            input,
            decoder,
            resampler: None,
            stream_index,
            time_base,
            draining: false,
        }))
    }

    /// The next run of samples, or `None` at the end of the file.
    /// Same send/receive conversation as video (see `VideoReader::next_frame`).
    pub fn next_chunk(&mut self) -> Result<Option<AudioChunk>> {
        loop {
            let mut decoded = ffmpeg::frame::Audio::empty();
            match self.decoder.receive_frame(&mut decoded) {
                Ok(()) => return self.convert(&decoded).map(Some),
                Err(ffmpeg::Error::Eof) => return Ok(None),
                Err(ffmpeg::Error::Other { errno }) if errno == ffmpeg::error::EAGAIN => {}
                Err(e) => return Err(e.into()),
            }
            self.feed()?;
        }
    }

    fn convert(&mut self, decoded: &ffmpeg::frame::Audio) -> Result<AudioChunk> {
        if self.resampler.is_none() {
            // Some files name no speaker layout; assume the usual one for
            // that many channels.
            let layout = if decoded.channel_layout().is_empty() {
                ChannelLayout::default(i32::from(decoded.channels()))
            } else {
                decoded.channel_layout()
            };
            self.resampler = Some(resampling::Context::get(
                decoded.format(),
                layout,
                decoded.rate(),
                Sample::F32(Type::Packed),
                ChannelLayout::STEREO,
                OUT_RATE,
            )?);
        }
        let resampler = self.resampler.as_mut().expect("just created");
        // Give the resampler room for everything this input can produce.
        // Changing the rate changes the sample count (44.1 kHz in, 48 kHz
        // out = 9% more); with too little room the surplus would pile up
        // inside the resampler and the sound would fall further and
        // further behind the picture.
        let room = decoded.samples() * OUT_RATE as usize / decoded.rate().max(1) as usize + 256;
        let mut out =
            ffmpeg::frame::Audio::new(Sample::F32(Type::Packed), room, ChannelLayout::STEREO);
        resampler.run(decoded, &mut out)?;
        // "Packed" means one buffer with channels interleaved. The buffer
        // may be longer than the valid part, so cut at the sample count.
        let bytes = &out.data(0)[..out.samples() * OUT_CHANNELS * 4];
        let samples = bytes
            .chunks_exact(4)
            .map(|b| f32::from_ne_bytes([b[0], b[1], b[2], b[3]]))
            .collect();
        Ok(AudioChunk {
            pts_s: decoded.timestamp().map(|t| t as f64 * self.time_base),
            samples,
        })
    }

    fn feed(&mut self) -> Result<()> {
        loop {
            let mut packet = ffmpeg::Packet::empty();
            match packet.read(&mut self.input) {
                Ok(()) if packet.stream() == self.stream_index => {
                    return Ok(self.decoder.send_packet(&packet)?);
                }
                Ok(()) => {} // video or subtitles: not ours, skip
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

    /// Continue from (just before) `seconds`. Sound has no keyframe problem:
    /// every packet decodes on its own, so this lands within a packet's
    /// length (tens of milliseconds) of the target.
    pub fn seek(&mut self, seconds: f64) -> Result<()> {
        seek_input(&mut self.input, seconds, SeekTo::Before)?;
        self.decoder.flush();
        // Drop sound still inside the resampler from the old position.
        self.resampler = None;
        self.draining = false;
        Ok(())
    }
}
