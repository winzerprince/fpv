mod play;

use fpv_decode::VideoReader;
use std::io::Write;
use std::process::ExitCode;
use std::time::Instant;

const USAGE: &str = "\
fpv: a fast video player (early: picture only, no sound yet)

  fpv FILE [--start SECONDS] [--length SECONDS] [--first-frame-only]
           [--screenshot OUT.ppm]
  fpv decode-bench FILE [--start SECONDS] [--seconds N]

Keys: q or Esc quit, f fullscreen.
decode-bench decodes without showing anything. Both print timing markers
that fpv-bench understands.";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("decode-bench") if args.len() >= 2 => decode_bench(&args[1], &args[2..]),
        Some(file) if !file.starts_with('-') => {
            play_options(&args[1..]).and_then(|opts| play::play(file, opts))
        }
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

fn number(args: &[String], name: &str) -> Result<Option<f64>, String> {
    match args.iter().position(|a| a == name) {
        None => Ok(None),
        Some(i) => args
            .get(i + 1)
            .and_then(|v| v.parse().ok())
            .map(Some)
            .ok_or(format!("{name} needs a number")),
    }
}

fn play_options(args: &[String]) -> Result<play::Options, String> {
    Ok(play::Options {
        start_s: number(args, "--start")?,
        length_s: number(args, "--length")?,
        first_frame_only: args.iter().any(|a| a == "--first-frame-only"),
        screenshot: args
            .iter()
            .position(|a| a == "--screenshot")
            .and_then(|i| args.get(i + 1).cloned()),
    })
}

/// Decode as fast as possible, no window, no sound. Shows the cost of our
/// own open + decode path, to compare with the `ffmpeg` tool on the same clip.
fn decode_bench(path: &str, args: &[String]) -> Result<(), String> {
    let start_at = number(args, "--start")?;
    let seconds = number(args, "--seconds")?;
    let err = |e: fpv_decode::Error| e.to_string();

    let t0 = Instant::now();
    let mut reader = VideoReader::open(path).map_err(err)?;
    let info = reader.info().clone();
    say(format_args!(
        "FPVBENCH opened ms={:.1} codec={} decoder={} size={}x{}",
        t0.elapsed().as_secs_f64() * 1000.0,
        info.codec,
        info.decoder,
        info.width,
        info.height
    ));
    if let Some(s) = start_at {
        reader.seek(s).map_err(err)?;
    }

    let mut frames = 0u64;
    let mut first_pts = None;
    while let Some(frame) = reader.next_frame().map_err(err)? {
        frames += 1;
        if frames == 1 {
            say(format_args!("FPVBENCH first_decoded"));
        }
        // Stop after `seconds` of video time, like `ffmpeg -t`.
        if let (Some(limit), Some(pts)) = (seconds, frame.pts_s()) {
            if pts - *first_pts.get_or_insert(pts) >= limit {
                break;
            }
        }
    }
    let secs = t0.elapsed().as_secs_f64();
    say(format_args!(
        "FPVBENCH decoded frames={frames} secs={secs:.3} fps={:.1}",
        frames as f64 / secs
    ));
    Ok(())
}

/// Print a marker line right away. Flushed so the harness can timestamp it;
/// errors ignored so a reader that went away (`| head`) does not crash us.
pub(crate) fn say(line: std::fmt::Arguments) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}
