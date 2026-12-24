mod osd;
mod play;
mod playlist;

use fpv_decode::VideoReader;
use play::Outcome;
use std::io::Write;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

const USAGE: &str = "\
fpv: a fast video player

  fpv FILE...    [--start SECONDS] [--volume 0-100] [--no-audio]
  fpv FOLDER     play every video in the folder, in name order

Keys
  space        pause / play
  left right   back / forward 5 seconds
  down up      back / forward 1 minute
  9 0          volume down / up        m  mute
  n p          next / previous file    (PageDown / PageUp too)
  f            fullscreen              q  quit
  Esc          leave fullscreen, or quit
  o            on-screen controls: auto -> always -> off

Mouse
  double click         fullscreen on / off
  move                 show the controls bar (it hides again by itself)
  click the bar        play / pause button, seek bar, volume bar

  --osd auto|always|off  how the controls bar starts (default auto)

Open one file and n / p walk through the other videos in its folder.
Neighbouring files are opened in the background so switching is instant
(--no-preload turns that off and saves memory).

Developer options
  --stats                print FPVBENCH measurement lines (used by fpv-bench)
  --length SECONDS       stop after this much video
  --first-frame-only     quit once the first picture is shown
  --screenshot OUT.ppm   save the first picture as the window shows it
  --debug                print internal state twice a second
  --script '2:right 4:space 6:q'
                         press keys by themselves, at seconds after start
                         (space left right up down esc q f m n o p 9 0,
                         click@X,Y dblclick shot)
  fpv decode-bench FILE [--start SECONDS] [--seconds N]
                         decode only, no window; prints timing markers";

/// Whether to print `FPVBENCH` measurement lines (`--stats`).
static STATS: AtomicBool = AtomicBool::new(false);

/// Options that are followed by a value.
const WITH_VALUE: &[&str] = &[
    "--start",
    "--length",
    "--screenshot",
    "--volume",
    "--seconds",
    "--script",
    "--osd",
];

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("decode-bench") if args.len() >= 2 => decode_bench(&args[1], &args[2..]),
        Some("-h" | "--help") | None => {
            println!("{USAGE}");
            Ok(())
        }
        Some("--version") => {
            println!("fpv {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Some(_) => play_all(&args),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("fpv: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Split the command line into file names and options.
fn files(args: &[String]) -> Vec<String> {
    let mut files = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if WITH_VALUE.contains(&args[i].as_str()) {
            i += 1; // skip the value too
        } else if !args[i].starts_with("--") {
            files.push(args[i].clone());
        }
        i += 1;
    }
    files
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

fn play_all(args: &[String]) -> Result<(), String> {
    let has = |name: &str| args.iter().any(|a| a == name);
    STATS.store(has("--stats"), Ordering::Relaxed);
    let named = files(args);
    if named.is_empty() {
        return Err(USAGE.to_string());
    }
    let list = playlist::build(&named);
    if list.files.is_empty() {
        return Err("no video files found there".into());
    }
    let path_at = |i: usize| list.files[i].to_string_lossy().into_owned();
    let mut index = list.index;
    let mut ctx = play::Context {
        window: None,
        warm: Vec::new(),
        volume: (number(args, "--volume")?.unwrap_or(100.0) / 100.0) as f32,
        switch_started: None,
        script: match args.iter().position(|a| a == "--script") {
            Some(i) => play::parse_script(args.get(i + 1).map_or("", |s| s))?,
            None => Vec::new(),
        },
        script_origin: None,
        osd: match args.iter().position(|a| a == "--osd") {
            Some(i) => args
                .get(i + 1)
                .and_then(|v| osd::Mode::parse(v))
                .ok_or("--osd needs one of: auto, always, off")?,
            None => osd::Mode::Auto,
        },
    };
    let mut first = true;
    loop {
        let path = path_at(index);
        // The files on either side, to be opened ahead of time.
        let mut neighbours = Vec::new();
        if !has("--no-preload") {
            if index + 1 < list.files.len() {
                neighbours.push(path_at(index + 1));
            }
            if index > 0 {
                neighbours.push(path_at(index - 1));
            }
        }
        let opts = play::Options {
            // Start position and length apply to the first file only.
            start_s: if first {
                number(args, "--start")?
            } else {
                None
            },
            length_s: if first {
                number(args, "--length")?
            } else {
                None
            },
            first_frame_only: has("--first-frame-only"),
            screenshot: args
                .iter()
                .position(|a| a == "--screenshot")
                .and_then(|i| args.get(i + 1).cloned()),
            no_audio: has("--no-audio"),
            debug: has("--debug"),
            neighbours,
        };
        first = false;
        let outcome = match play::play(&path, opts, &mut ctx) {
            Ok(outcome) => outcome,
            // A broken file in a folder should not end the session.
            Err(e) if list.files.len() > 1 => {
                eprintln!("fpv: {path}: {e}");
                Outcome::Next
            }
            Err(e) => return Err(e),
        };
        index = match outcome {
            Outcome::Quit => return Ok(()),
            Outcome::Ended if !list.auto_advance => return Ok(()),
            Outcome::Ended | Outcome::Next if index + 1 < list.files.len() => index + 1,
            Outcome::Ended | Outcome::Next => return Ok(()),
            Outcome::Previous => index.saturating_sub(1),
        };
        ctx.switch_started = Some(Instant::now());
    }
}

/// Decode as fast as possible, no window, no sound. Shows the cost of our
/// own open + decode path, to compare with the `ffmpeg` tool on the same clip.
fn decode_bench(path: &str, args: &[String]) -> Result<(), String> {
    STATS.store(true, Ordering::Relaxed);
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
        reader.seek(s, fpv_decode::SeekTo::Before).map_err(err)?;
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

/// Print a measurement line right away, if `--stats` asked for them.
/// Flushed so the harness can timestamp it; errors ignored so a reader
/// that went away (`| head`) does not crash us.
pub(crate) fn say(line: std::fmt::Arguments) {
    if !STATS.load(Ordering::Relaxed) {
        return;
    }
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_separated_from_options_and_their_values() {
        let args: Vec<String> = [
            "a.mkv",
            "--start",
            "30",
            "--no-audio",
            "b.mkv",
            "--volume",
            "50",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(files(&args), ["a.mkv", "b.mkv"]);
        assert_eq!(number(&args, "--start"), Ok(Some(30.0)));
        assert_eq!(number(&args, "--length"), Ok(None));
    }

    #[test]
    fn option_missing_its_number_is_reported() {
        let args: Vec<String> = ["a.mkv", "--start"].map(String::from).to_vec();
        assert!(number(&args, "--start").is_err());
    }
}
