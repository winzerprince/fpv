use fpv_bench::players::{self, Job, Metrics, Test};
use fpv_bench::report::{self, Row, CLIP_INFO};
use fpv_bench::{manifest, probe, procstat, runner, stats};
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

const USAGE: &str = "\
fpv-bench: measure video players on your own clips

  fpv-bench run --clips FILE --out FILE.csv [--length SECONDS] [--only NAME,NAME]
                [--fpv PATH]
  fpv-bench report FILE.csv

--clips   text file, one `alias<TAB>path` per line (see bench/clips.example.tsv)
--length  seconds of playback per test (default 15)
--fpv     the fpv binary to measure (default: the one built next to fpv-bench)
--only    run just these players: mpv-default, mpv-hwdec, mpv-fast, vlc, ffmpeg-decode, fpv-decode, fpv

Windows will open while it runs. Leave the machine alone for clean numbers.";

/// The mpv setups we compare. Name, extra flags.
const MPV_CONFIGS: &[(&str, &[&str])] = &[
    ("mpv-default", &[]),
    ("mpv-hwdec", &["--hwdec=auto"]),
    ("mpv-fast", &["--hwdec=auto", "--profile=fast"]),
];
const STARTUP_RUNS: usize = 3;
/// One-minute load average above which we warn that results are unreliable.
const BUSY_LOAD: f64 = 1.5;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("run") => run(&args[1..]),
        Some("report") if args.len() == 2 => fs::read_to_string(&args[1])
            .map(|t| print!("{}", report::markdown(&report::parse_csv(&t))))
            .map_err(|e| format!("{}: {e}", args[1])),
        _ => Err(USAGE.to_string()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn flag<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    let i = args.iter().position(|a| a == name)?;
    args.get(i + 1).map(String::as_str)
}

fn run(args: &[String]) -> Result<(), String> {
    let clips_path = flag(args, "--clips").ok_or(USAGE)?;
    let out_path = flag(args, "--out").ok_or(USAGE)?;
    let length_s: f64 = match flag(args, "--length") {
        Some(v) => v.parse().map_err(|_| "--length needs a number")?,
        None => 15.0,
    };
    let only: Option<Vec<&str>> = flag(args, "--only").map(|v| v.split(',').collect());
    let wanted = |name: &str| only.as_ref().is_none_or(|o| o.contains(&name));

    let text = fs::read_to_string(clips_path).map_err(|e| format!("{clips_path}: {e}"))?;
    let clips = manifest::parse(&text)?;

    // The Lua probe is compiled into this binary; mpv needs it as a file.
    let lua: PathBuf = std::env::temp_dir().join(format!("fpv_probe_{}.lua", std::process::id()));
    fs::write(&lua, include_str!("mpv_probe.lua")).map_err(|e| e.to_string())?;

    // The fpv binary built next to this one (same target directory).
    // ...unless --fpv points at another one (an installed release build).
    let fpv: PathBuf = match flag(args, "--fpv") {
        Some(path) => PathBuf::from(path),
        None => std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("fpv")))
            .unwrap_or_default(),
    };

    let mut csv = fs::File::create(out_path).map_err(|e| format!("{out_path}: {e}"))?;
    writeln!(csv, "{}", report::HEADER).map_err(|e| e.to_string())?;
    // Write each number as soon as we have it: a crash late in a long run
    // must not lose the earlier results.
    let mut emit = |clip: &str, player: &str, metric: &str, value: String| {
        eprintln!("  {player:14} {metric:20} {value}");
        let row = Row {
            clip: clip.into(),
            player: player.into(),
            metric: metric.into(),
            value,
        };
        let _ = writeln!(csv, "{}", report::to_csv_line(&row));
        let _ = csv.flush();
    };

    for clip in &clips {
        eprintln!("== {}", clip.alias);
        let info = match probe::probe(&clip.path) {
            Ok(i) => i,
            Err(e) => {
                eprintln!("  skipped: {e}");
                continue;
            }
        };
        let a = clip.alias.as_str();
        emit(a, CLIP_INFO, "codec", info.codec.clone());
        emit(a, CLIP_INFO, "width", info.width.to_string());
        emit(a, CLIP_INFO, "height", info.height.to_string());
        emit(a, CLIP_INFO, "fps", format!("{:.3}", info.fps));
        emit(
            a,
            CLIP_INFO,
            "duration_s",
            format!("{:.0}", info.duration_s),
        );

        // Other programs competing for the CPU ruin timings. Record the load
        // so a reader of the results can tell a clean run from a noisy one.
        if let Some(load) = procstat::system_load_1m() {
            emit(a, CLIP_INFO, "load_1m", format!("{load:.2}"));
            if load > BUSY_LOAD {
                eprintln!("  WARNING: machine is busy (load {load:.2}); numbers will be off");
            }
        }

        let job = Job {
            clip: &clip.path,
            // Start 40% in: past intros, and far enough that nothing is cached
            // from the startup runs.
            start_s: (info.duration_s * 0.4).floor(),
            length_s,
            lua: &lua,
        };
        let play_timeout = Duration::from_secs_f64(length_s * 3.0 + 30.0);

        if wanted("ffmpeg-decode") {
            let out = exec(&mut players::ffmpeg_cmd(&job), play_timeout, None);
            record(
                &mut emit,
                a,
                "ffmpeg-decode",
                out.map(|o| players::ffmpeg_metrics(&o, info.fps)),
            );
        }
        if wanted("fpv-decode") && fpv.exists() {
            let cmd = |t| players::fpv_decode_cmd(&fpv, t, &job);
            let first = exec(&mut cmd(Test::Startup), Duration::from_secs(30), None);
            record(
                &mut emit,
                a,
                "fpv-decode",
                first.map(|o| players::fpv_decode_metrics(Test::Startup, &o, info.fps)),
            );
            let out = exec(&mut cmd(Test::Playback), play_timeout, None);
            record(
                &mut emit,
                a,
                "fpv-decode",
                out.map(|o| players::fpv_decode_metrics(Test::Playback, &o, info.fps)),
            );
        }
        for (name, extra) in MPV_CONFIGS.iter().filter(|(n, _)| wanted(n)) {
            let cmd = |t| players::mpv_cmd(extra, t, &job);
            let first = startup(|| {
                exec(&mut cmd(Test::Startup), Duration::from_secs(30), None)
                    .map(|o| players::mpv_metrics(Test::Startup, &o))
            });
            record(&mut emit, a, name, first);
            for (test, timeout) in [
                (Test::Playback, play_timeout),
                (Test::Seek, Duration::from_secs(90)),
            ] {
                let out = exec(&mut cmd(test), timeout, None);
                record(
                    &mut emit,
                    a,
                    name,
                    out.map(|o| players::mpv_metrics(test, &o)),
                );
            }
        }
        if wanted("fpv") && fpv.exists() {
            let cmd = |t| players::fpv_cmd(&fpv, t, &job);
            let first = startup(|| {
                exec(&mut cmd(Test::Startup), Duration::from_secs(30), None)
                    .map(|o| players::fpv_metrics(Test::Startup, &o))
            });
            record(&mut emit, a, "fpv", first);
            for (test, timeout) in [
                (Test::Playback, play_timeout),
                (Test::Seek, Duration::from_secs(90)),
            ] {
                let out = exec(&mut cmd(test), timeout, None);
                record(
                    &mut emit,
                    a,
                    "fpv",
                    out.map(|o| players::fpv_metrics(test, &o)),
                );
            }
        }
        if wanted("vlc") {
            // VLC cannot quit after one frame, so we kill it when the frame shows.
            let first = startup(|| {
                exec(
                    &mut players::vlc_cmd(Test::Startup, &job),
                    Duration::from_secs(30),
                    Some(players::VLC_FIRST_PICTURE),
                )
                .map(|o| players::vlc_metrics(Test::Startup, &o))
            });
            record(&mut emit, a, "vlc", first);
            let out = exec(
                &mut players::vlc_cmd(Test::Playback, &job),
                play_timeout,
                None,
            );
            record(
                &mut emit,
                a,
                "vlc",
                out.map(|o| players::vlc_metrics(Test::Playback, &o)),
            );
        }
    }
    let _ = fs::remove_file(&lua);
    eprintln!("done: {out_path}  (make a table with: fpv-bench report {out_path})");
    Ok(())
}

fn exec(
    cmd: &mut std::process::Command,
    timeout: Duration,
    stop_at: Option<&str>,
) -> Result<runner::Output, String> {
    let out = runner::run(cmd, timeout, |l| stop_at.is_some_and(|s| l.contains(s)))
        .map_err(|e| format!("cannot start {:?}: {e}", cmd.get_program()))?;
    if out.timed_out {
        // Show what the player said last: a hang is a finding worth explaining.
        for l in out.lines.iter().rev().take(5).rev() {
            eprintln!("    | {:7.1}s {}", l.at.as_secs_f64(), l.text);
        }
        return Err(format!(
            "{:?} hung, killed after {timeout:?}",
            cmd.get_program()
        ));
    }
    Ok(out)
}

/// Startup is run several times and the median first-frame time reported.
/// The first run also warms the disk cache, like reopening a file you just saw.
fn startup(mut once: impl FnMut() -> Result<Metrics, String>) -> Result<Metrics, String> {
    let mut times = Vec::new();
    for _ in 0..STARTUP_RUNS {
        if let Some((_, ms)) = once()?.first() {
            times.push(*ms);
        }
    }
    Ok(stats::median(&times)
        .map(|m| vec![("first_frame_ms", m)])
        .unwrap_or_default())
}

fn record(
    emit: &mut impl FnMut(&str, &str, &str, String),
    clip: &str,
    player: &str,
    result: Result<Metrics, String>,
) {
    match result {
        Ok(metrics) => {
            for (name, value) in metrics {
                emit(clip, player, name, format!("{value:.2}"));
            }
        }
        // A failed test is recorded as a gap, never as a made-up number.
        Err(e) => eprintln!("  {player}: FAILED: {e}"),
    }
}
