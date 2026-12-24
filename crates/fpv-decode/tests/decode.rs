//! End-to-end tests on a tiny clip made with the `ffmpeg` command-line tool:
//! 2 seconds, 320x240, 30 frames per second, a keyframe every 10 frames.

use fpv_decode::{AudioReader, Layout, SeekTo, VideoReader};
use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;

fn clip() -> &'static PathBuf {
    static CLIP: OnceLock<PathBuf> = OnceLock::new();
    CLIP.get_or_init(|| {
        let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("testsrc.mkv");
        let ok = Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
            .arg("testsrc=duration=2:size=320x240:rate=30")
            .args(["-c:v", "mpeg4", "-g", "10"])
            .arg(&path)
            .status()
            .expect("the ffmpeg tool is needed to make the test clip")
            .success();
        assert!(ok, "ffmpeg could not make the test clip");
        path
    })
}

#[test]
fn reports_what_the_file_contains() {
    let reader = VideoReader::open(clip()).unwrap();
    let info = reader.info();
    assert_eq!((info.width, info.height), (320, 240));
    assert!((info.fps - 30.0).abs() < 0.01);
    assert!((info.duration_s - 2.0).abs() < 0.1);
    assert_eq!(info.codec, "mpeg4");
}

#[test]
fn decodes_every_frame_in_order() {
    let mut reader = VideoReader::open(clip()).unwrap();
    let mut times = Vec::new();
    while let Some(frame) = reader.next_frame().unwrap() {
        assert_eq!((frame.width(), frame.height()), (320, 240));
        times.push(frame.pts_s().expect("every frame has a time"));
    }
    assert_eq!(times.len(), 60);
    assert!(times[0].abs() < 0.001, "first frame is at time zero");
    assert!(times.windows(2).all(|w| w[1] > w[0]), "times only go up");
    // After the end, asking again keeps saying "no more" instead of failing.
    assert!(reader.next_frame().unwrap().is_none());
}

#[test]
fn seek_lands_on_the_keyframe_at_or_before_the_target() {
    let mut reader = VideoReader::open(clip()).unwrap();
    reader.next_frame().unwrap();
    reader.seek(1.1, SeekTo::Before).unwrap();
    let t = reader.next_frame().unwrap().unwrap().pts_s().unwrap();
    // Keyframes sit every 1/3 s, so the one before 1.1 s is at 1.0 s.
    assert!((t - 1.0).abs() < 0.001, "landed at {t}");
    // Seeking backwards works too.
    reader.seek(0.0, SeekTo::Before).unwrap();
    assert!(reader.next_frame().unwrap().unwrap().pts_s().unwrap() < 0.001);
}

#[test]
fn seek_works_after_reaching_the_end() {
    let mut reader = VideoReader::open(clip()).unwrap();
    while reader.next_frame().unwrap().is_some() {}
    reader.seek(0.0, SeekTo::Before).unwrap();
    assert!(reader.next_frame().unwrap().is_some());
}

#[test]
fn missing_file_is_an_error_not_a_crash() {
    let err = VideoReader::open("/no/such/file.mkv").err().unwrap();
    assert!(err.to_string().contains("/no/such/file.mkv"));
}

#[test]
fn file_without_video_is_an_error() {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("audio-only.mka");
    let ok = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", "sine=duration=1"])
        .args(["-c:a", "pcm_s16le"])
        .arg(&path)
        .status()
        .unwrap()
        .success();
    assert!(ok);
    assert!(VideoReader::open(&path).is_err());
}

#[test]
fn frames_expose_their_three_planes() {
    let mut reader = VideoReader::open(clip()).unwrap();
    let frame = reader.next_frame().unwrap().unwrap();
    assert_eq!(frame.layout(), Layout::Yuv420p8);
    let sizes: Vec<_> = (0..3)
        .map(|i| (frame.plane(i).width, frame.plane(i).height))
        .collect();
    assert_eq!(sizes, [(320, 240), (160, 120), (160, 120)]);
    for i in 0..3 {
        let p = frame.plane(i);
        assert!(p.stride >= p.width as usize);
        assert!(p.data.len() >= p.stride * p.height as usize);
    }
    // The test pattern is not a flat colour: brightness must vary.
    let y = frame.plane(0);
    let row = &y.data[..y.width as usize];
    assert!(row.iter().max() != row.iter().min());
}

#[test]
fn forward_seek_lands_on_the_keyframe_at_or_after_the_target() {
    let mut reader = VideoReader::open(clip()).unwrap();
    reader.seek(1.1, SeekTo::After).unwrap();
    let t = reader.next_frame().unwrap().unwrap().pts_s().unwrap();
    assert!((t - 4.0 / 3.0).abs() < 0.001, "landed at {t}");
}

/// 2 seconds of picture plus a 440 Hz mono tone at 44.1 kHz, so reading it
/// must both resample (to 48 kHz) and widen (to stereo).
fn clip_with_sound() -> &'static PathBuf {
    static CLIP: OnceLock<PathBuf> = OnceLock::new();
    CLIP.get_or_init(|| {
        let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("with-sound.mkv");
        let ok = Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
            .arg("testsrc=duration=2:size=320x240:rate=30")
            .args([
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=2:sample_rate=44100",
            ])
            .args(["-c:v", "mpeg4", "-c:a", "flac"])
            .arg(&path)
            .status()
            .unwrap()
            .success();
        assert!(ok);
        path
    })
}

#[test]
fn audio_comes_out_as_48k_stereo_floats() {
    let mut reader = AudioReader::open(clip_with_sound())
        .unwrap()
        .expect("has sound");
    let mut samples = Vec::new();
    let mut first_pts = None;
    while let Some(chunk) = reader.next_chunk().unwrap() {
        first_pts.get_or_insert(chunk.pts_s.unwrap());
        samples.extend(chunk.samples);
    }
    assert!(first_pts.unwrap().abs() < 0.01);
    // 2 s x 48000 frames x 2 channels, give or take resampler edges.
    let expected = 2.0 * 48_000.0 * 2.0;
    assert!(
        (samples.len() as f64 - expected).abs() < expected * 0.02,
        "{}",
        samples.len()
    );
    let peak = samples.iter().fold(0f32, |m, s| m.max(s.abs()));
    assert!(peak > 0.05 && peak <= 1.0, "peak {peak}");
    // Mono source: left and right must carry the same signal.
    assert!(samples
        .chunks_exact(2)
        .all(|lr| (lr[0] - lr[1]).abs() < 1e-4));
}

#[test]
fn audio_seek_starts_close_to_the_target() {
    let mut reader = AudioReader::open(clip_with_sound()).unwrap().unwrap();
    reader.seek(1.0).unwrap();
    let pts = reader.next_chunk().unwrap().unwrap().pts_s.unwrap();
    assert!(pts <= 1.0 && pts > 0.8, "landed at {pts}");
}

#[test]
fn file_without_sound_gives_no_audio_reader() {
    assert!(AudioReader::open(clip()).unwrap().is_none());
}
