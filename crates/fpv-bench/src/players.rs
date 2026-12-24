//! How to launch each player for each test, and how to turn its output into
//! named numbers ("metrics").
//!
//! Adding a player = one `*_cmd` function + one `*_metrics` function here.

use crate::markers;
use crate::runner::Output;
use crate::stats;
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Test {
    /// Open the file from the beginning; how long until the first frame?
    Startup,
    /// Play a stretch from the middle; how many frames dropped, how much CPU?
    Playback,
    /// Jump around the file; how long does each jump take?
    Seek,
}

pub struct Job<'a> {
    pub clip: &'a Path,
    /// Where the playback test starts, in seconds.
    pub start_s: f64,
    /// How long the playback test plays, in seconds.
    pub length_s: f64,
    /// Path of the Lua probe script on disk (mpv only).
    pub lua: &'a Path,
}

pub type Metrics = Vec<(&'static str, f64)>;

fn ms(d: std::time::Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

fn resource_metrics(out: &Output, m: &mut Metrics) {
    m.push(("cpu_pct", out.cpu_pct()));
    m.push(("peak_rss_mb", out.last.peak_rss_kb as f64 / 1024.0));
}

// ---------------------------------------------------------------- mpv

pub fn mpv_cmd(extra: &[&str], test: Test, job: &Job) -> Command {
    let mut c = Command::new("mpv");
    // --no-config: measure mpv itself, not the local user's tweaks.
    // --mute: audio output still runs (we want to see underruns), just silent.
    c.args(["--no-config", "--quiet", "--mute=yes"]);
    c.arg(format!("--script={}", job.lua.display()));
    c.args(extra);
    let mode = match test {
        Test::Startup => "startup",
        Test::Playback => {
            c.arg(format!("--start={}", job.start_s));
            c.arg(format!("--length={}", job.length_s));
            "playback"
        }
        Test::Seek => "seek",
    };
    c.env("FPVBENCH_MODE", mode);
    c.arg("--").arg(job.clip);
    c
}

pub fn mpv_metrics(test: Test, out: &Output) -> Metrics {
    let marks: Vec<_> = out
        .lines
        .iter()
        .filter_map(|l| markers::parse(&l.text).map(|m| (l.at, m)))
        .collect();
    let mut m = Metrics::new();
    match test {
        Test::Startup => {
            if let Some((at, _)) = marks.iter().find(|(_, m)| m.event == "first_frame") {
                m.push(("first_frame_ms", ms(*at)));
            }
        }
        Test::Playback => {
            let all: Vec<_> = marks.iter().filter(|(_, m)| m.event == "stats").collect();
            // Counters only go up, so the last report holds the totals.
            if let Some((_, last)) = all.last() {
                for (name, key) in [
                    ("dropped_at_display", "drop_vo"),
                    ("dropped_at_decoder", "drop_dec"),
                    ("mistimed_frames", "mistimed"),
                    ("delayed_frames", "delayed"),
                ] {
                    m.push((name, last.num(key).unwrap_or(0.0)));
                }
            }
            let drift: Vec<f64> = all
                .iter()
                .filter_map(|(_, s)| s.num("avsync"))
                .map(|v| v.abs() * 1000.0)
                .collect();
            if let Some(worst) = stats::max(&drift) {
                m.push(("worst_av_drift_ms", worst));
            }
            m.push((
                "audio_underruns",
                out.count_lines_containing(&["underrun"]) as f64,
            ));
            resource_metrics(out, &mut m);
        }
        Test::Seek => {
            let times: Vec<f64> = marks
                .iter()
                .filter(|(_, m)| m.event == "seek")
                .filter_map(|(_, m)| m.num("ms"))
                .collect();
            if let (Some(med), Some(max)) = (stats::median(&times), stats::max(&times)) {
                m.push(("seek_median_ms", med));
                m.push(("seek_worst_ms", max));
            }
        }
    }
    m
}

// ---------------------------------------------------------------- VLC

/// VLC 3 prints this (at -vv) when the decoder hands over its first frame.
pub const VLC_FIRST_PICTURE: &str = "Received first picture";

pub fn vlc_cmd(test: Test, job: &Job) -> Command {
    let mut c = Command::new("vlc");
    // -I dummy: no GUI, just the video window. --gain=0: silent but audio runs.
    c.args([
        "-I",
        "dummy",
        "--ignore-config",
        "--play-and-exit",
        "--gain=0",
        "-vv",
    ]);
    if test == Test::Playback {
        c.arg(format!("--start-time={}", job.start_s));
        c.arg(format!("--run-time={}", job.length_s));
    }
    c.arg(job.clip).arg("vlc://quit");
    c
}

pub fn vlc_metrics(test: Test, out: &Output) -> Metrics {
    let mut m = Metrics::new();
    match test {
        Test::Startup => {
            if let Some(l) = out.first_line_containing(VLC_FIRST_PICTURE) {
                m.push(("first_frame_ms", ms(l.at)));
            }
        }
        Test::Playback => {
            // VLC has no counters we can read from outside, so count its
            // own complaints in the log.
            m.push((
                "dropped_at_display",
                out.count_lines_containing(&["picture is too late to be displayed"]) as f64,
            ));
            m.push((
                "delayed_frames",
                out.count_lines_containing(&["picture might be displayed late"]) as f64,
            ));
            m.push((
                "dropped_at_decoder",
                out.count_lines_containing(&["More than", "dropping frame", "late picture skipped"])
                    as f64,
            ));
            m.push((
                "audio_underruns",
                out.count_lines_containing(&[
                    "underflow",
                    "underrun",
                    "playback way too",
                    "deadlock",
                ]) as f64,
            ));
            resource_metrics(out, &mut m);
        }
        Test::Seek => {} // not measurable from outside without scripting VLC
    }
    m
}

// ---------------------------------------------------------------- ffmpeg

/// Decode-only run: no window, no audio, no pacing. Tells us the fastest this
/// machine can possibly decode the clip — the ceiling for every player.
pub fn ffmpeg_cmd(job: &Job) -> Command {
    let mut c = Command::new("ffmpeg");
    c.args(["-hide_banner", "-ss", &job.start_s.to_string()]);
    c.args(["-t", &job.length_s.to_string(), "-i"])
        .arg(job.clip);
    c.args(["-an", "-f", "null", "-"]);
    c
}

/// ffmpeg redraws a status line like `frame=  123 fps= 45 ...`; take the last.
pub fn last_ffmpeg_frame_count(out: &Output) -> Option<f64> {
    out.lines
        .iter()
        .rev()
        .find_map(|l| l.text.trim_start().strip_prefix("frame="))
        .and_then(|rest| rest.split_whitespace().next()?.parse().ok())
}

pub fn ffmpeg_metrics(out: &Output, clip_fps: f64) -> Metrics {
    let mut m = Metrics::new();
    if let Some(frames) = last_ffmpeg_frame_count(out) {
        let fps = frames / out.wall.as_secs_f64();
        m.push(("decode_fps", fps));
        // Above 1.0 = decoding is faster than real time. Below = no player
        // can show every frame of this clip on this machine.
        m.push(("decode_speed_x", fps / clip_fps));
    }
    resource_metrics(out, &mut m);
    m
}

// ---------------------------------------------------------------- fpv

/// fpv playing in a window. It prints the same markers as the mpv probe
/// script, so `mpv_metrics` reads its drop counters too.
pub fn fpv_cmd(fpv: &Path, test: Test, job: &Job) -> Command {
    let mut c = Command::new(fpv);
    // Volume 0: the sound path runs in full, silently (like mpv --mute).
    c.arg(job.clip)
        .args(["--volume", "0", "--stats", "--no-preload"]);
    match test {
        Test::Startup => c.arg("--first-frame-only"),
        Test::Playback => c
            .args(["--start", &job.start_s.to_string()])
            .args(["--length", &job.length_s.to_string()]),
        // Scripted key presses: a mix of short and long, forward and back.
        Test::Seek => c.args(["--script", "1:right 2:up 3:left 4:down 5:up 6.5:q"]),
    };
    c
}

pub fn fpv_metrics(test: Test, out: &Output) -> Metrics {
    let mut m = mpv_metrics(test, out);
    if test == Test::Playback {
        // Extra detail only fpv reports: cost of upload + draw + present.
        let last = out
            .lines
            .iter()
            .rev()
            .find_map(|l| markers::parse(&l.text).filter(|m| m.event == "stats"));
        for key in ["shown", "catch_ups", "show_ms_avg", "show_ms_max"] {
            if let Some(v) = last.as_ref().and_then(|s| s.num(key)) {
                m.push((key, v));
            }
        }
    }
    m
}

/// fpv's own decode path with no window: `fpv decode-bench`. Comparable to
/// `ffmpeg_cmd`, so we can see what our glue around FFmpeg costs.
pub fn fpv_decode_cmd(fpv: &Path, test: Test, job: &Job) -> Command {
    let mut c = Command::new(fpv);
    c.arg("decode-bench").arg(job.clip);
    match test {
        // Zero seconds: stop right after the first picture.
        Test::Startup => c.args(["--seconds", "0"]),
        _ => c
            .args(["--start", &job.start_s.to_string()])
            .args(["--seconds", &job.length_s.to_string()]),
    };
    c
}

pub fn fpv_decode_metrics(test: Test, out: &Output, clip_fps: f64) -> Metrics {
    let mark = |event: &str| {
        out.lines.iter().find_map(|l| {
            markers::parse(&l.text)
                .filter(|m| m.event == event)
                .map(|m| (l.at, m))
        })
    };
    let mut m = Metrics::new();
    if test == Test::Startup {
        if let Some(open) = mark("opened").and_then(|(_, o)| o.num("ms")) {
            m.push(("open_ms", open));
        }
        if let Some((at, _)) = mark("first_decoded") {
            m.push(("first_decoded_ms", ms(at)));
        }
        return m;
    }
    if let Some(frames) = mark("decoded").and_then(|(_, d)| d.num("frames")) {
        // Same formula as for ffmpeg: frames over the whole process lifetime.
        let fps = frames / out.wall.as_secs_f64();
        m.push(("decode_fps", fps));
        m.push(("decode_speed_x", fps / clip_fps));
    }
    resource_metrics(out, &mut m);
    m
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::procstat::Sample;
    use crate::runner::Line;
    use std::time::Duration;

    fn output(lines: &[(u64, &str)]) -> Output {
        Output {
            lines: lines
                .iter()
                .map(|(at, t)| Line {
                    at: Duration::from_millis(*at),
                    text: t.to_string(),
                })
                .collect(),
            wall: Duration::from_secs(10),
            last: Sample {
                cpu_ticks: 1500,
                peak_rss_kb: 204800,
            },
            last_at: Duration::from_secs(10),
            timed_out: false,
        }
    }

    fn get(m: &Metrics, name: &str) -> Option<f64> {
        m.iter().find(|(n, _)| *n == name).map(|(_, v)| *v)
    }

    #[test]
    fn mpv_startup_uses_arrival_time_of_first_frame_marker() {
        let out = output(&[(5, "noise"), (432, "[mpv_probe] FPVBENCH first_frame")]);
        let m = mpv_metrics(Test::Startup, &out);
        assert_eq!(get(&m, "first_frame_ms"), Some(432.0));
    }

    #[test]
    fn mpv_playback_takes_last_counters_and_worst_drift() {
        let out = output(&[
            (
                1,
                "FPVBENCH stats drop_vo=1 drop_dec=0 mistimed=0 delayed=0 avsync=-0.2500",
            ),
            (2, "[ao] Audio device underrun detected."),
            (
                3,
                "FPVBENCH stats drop_vo=7 drop_dec=2 mistimed=4 delayed=1 avsync=0.0100",
            ),
        ]);
        let m = mpv_metrics(Test::Playback, &out);
        assert_eq!(get(&m, "dropped_at_display"), Some(7.0));
        assert_eq!(get(&m, "dropped_at_decoder"), Some(2.0));
        assert_eq!(get(&m, "worst_av_drift_ms"), Some(250.0));
        assert_eq!(get(&m, "audio_underruns"), Some(1.0));
        assert_eq!(get(&m, "cpu_pct"), Some(150.0));
        assert_eq!(get(&m, "peak_rss_mb"), Some(200.0));
    }

    #[test]
    fn mpv_seek_reports_median_and_worst() {
        let out = output(&[
            (1, "FPVBENCH seek ms=100.0"),
            (2, "FPVBENCH seek ms=900.0"),
            (3, "FPVBENCH seek ms=200.0"),
        ]);
        let m = mpv_metrics(Test::Seek, &out);
        assert_eq!(get(&m, "seek_median_ms"), Some(200.0));
        assert_eq!(get(&m, "seek_worst_ms"), Some(900.0));
    }

    #[test]
    fn no_markers_means_no_metric_rather_than_a_fake_zero() {
        assert!(mpv_metrics(Test::Startup, &output(&[])).is_empty());
        assert!(mpv_metrics(Test::Seek, &output(&[])).is_empty());
    }

    #[test]
    fn vlc_counts_log_complaints() {
        let out = output(&[
            (300, "main decoder debug: Received first picture"),
            (
                400,
                "main video output warning: picture is too late to be displayed (missing 80 ms)",
            ),
            (
                500,
                "main video output warning: picture is too late to be displayed (missing 90 ms)",
            ),
            (
                600,
                "main video output debug: picture might be displayed late (missing 9 ms)",
            ),
        ]);
        assert_eq!(
            get(&vlc_metrics(Test::Startup, &out), "first_frame_ms"),
            Some(300.0)
        );
        let m = vlc_metrics(Test::Playback, &out);
        assert_eq!(get(&m, "dropped_at_display"), Some(2.0));
        assert_eq!(get(&m, "delayed_frames"), Some(1.0));
    }

    #[test]
    fn ffmpeg_speed_is_frames_over_wall_time_relative_to_clip_rate() {
        let out = output(&[
            (1, "frame=  100 fps= 50 q=-0.0 size=N/A"),
            (2, "frame=  300 fps= 30 q=-0.0 Lsize=N/A"),
            (3, "video:5kB audio:0kB"),
        ]);
        let m = ffmpeg_metrics(&out, 60.0);
        assert_eq!(get(&m, "decode_fps"), Some(30.0));
        assert_eq!(get(&m, "decode_speed_x"), Some(0.5));
    }

    #[test]
    fn fpv_playback_adds_show_cost_to_the_common_counters() {
        let out = output(&[(
            1,
            "FPVBENCH stats shown=297 drop_vo=3 drop_dec=0 mistimed=0 delayed=0 avsync=0 \
             show_ms_avg=1.76 show_ms_max=98.79",
        )]);
        let m = fpv_metrics(Test::Playback, &out);
        assert_eq!(get(&m, "dropped_at_display"), Some(3.0));
        assert_eq!(get(&m, "shown"), Some(297.0));
        assert_eq!(get(&m, "show_ms_avg"), Some(1.76));
    }

    #[test]
    fn fpv_decode_startup_reports_open_and_first_picture() {
        let out = output(&[
            (
                9,
                "FPVBENCH opened ms=6.5 codec=av1 decoder=libdav1d size=3840x2160",
            ),
            (140, "FPVBENCH first_decoded"),
        ]);
        let m = fpv_decode_metrics(Test::Startup, &out, 24.0);
        assert_eq!(get(&m, "open_ms"), Some(6.5));
        assert_eq!(get(&m, "first_decoded_ms"), Some(140.0));
    }

    #[test]
    fn fpv_decode_speed_uses_same_formula_as_ffmpeg() {
        let out = output(&[(9000, "FPVBENCH decoded frames=300 secs=9.000 fps=33.3")]);
        let m = fpv_decode_metrics(Test::Playback, &out, 60.0);
        assert_eq!(get(&m, "decode_fps"), Some(30.0));
        assert_eq!(get(&m, "decode_speed_x"), Some(0.5));
    }

    #[test]
    fn mpv_command_line_matches_the_test() {
        let job = Job {
            clip: Path::new("/v/a.webm"),
            start_s: 12.5,
            length_s: 15.0,
            lua: Path::new("/tmp/p.lua"),
        };
        let args = |t| -> Vec<String> {
            mpv_cmd(&["--hwdec=auto"], t, &job)
                .get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect()
        };
        let playback = args(Test::Playback);
        assert!(playback.contains(&"--start=12.5".to_string()));
        assert!(playback.contains(&"--hwdec=auto".to_string()));
        assert!(!args(Test::Startup).iter().any(|a| a.starts_with("--start")));
        // "--" guards against clip names that start with a dash.
        assert_eq!(&playback[playback.len() - 2..], ["--", "/v/a.webm"]);
    }
}
