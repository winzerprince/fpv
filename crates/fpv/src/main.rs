mod play;
mod playlist;

use fpv_decode::VideoReader;
use play::Outcome;
use std::io::Write;
use std::process::ExitCode;
use std::time::Instant;

const USAGE: &str = "\
fpv: a fast video player

  fpv FILE...  [--start SECONDS] [--volume 0-100] [--no-audio]

Keys
  space        pause / play
  left right   back / forward 5 seconds
  down up      back / forward 1 minute
  9 0          volume down / up        m  mute
  n p          next / previous file    (PageDown / PageUp too)
  f            fullscreen              q  quit (Esc too)

Open one file and n / p walk through the other videos in its folder.

Developer options
  --length SECONDS       stop after this much video
  --first-frame-only     quit once the first picture is shown
  --screenshot OUT.ppm   save the first picture as the window shows it
  --debug                print internal state twice a second
  --script '2:right 4:space 6:q'
                         press keys by themselves, at seconds after start
                         (space left right up down q f m n p 9 0)
  fpv decode-bench FILE [--start SECONDS] [--seconds N]
                         decode only, no window; prints timing markers";

/// Options that are followed by a value.
const WITH_VALUE: &[&str] = &[
    "--start",
    "--length",
    "--screenshot",
    "--volume",
    "--seconds",
    "--script",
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
    let named = files(args);
    if named.is_empty() {
        return Err(USAGE.to_string());
    }
    let explicit_list = named.len() > 1;
    let (list, mut index) = playlist::build(&named);
    let mut volume = (number(args, "--volume")?.unwrap_or(100.0) / 100.0) as f32;
    let mut first = true;
    loop {
        let path = list[index].to_string_lossy();
        let opts = play::Options {
            // Start position and length apply to the file that was asked for.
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
            volume,
            no_audio: has("--no-audio"),
            debug: has("--debug"),
            script: match args.iter().position(|a| a == "--script") {
                Some(i) if first => play::parse_script(args.get(i + 1).map_or("", |s| s))?,
                _ => Vec::new(),
            },
        };
        first = false;
        let (outcome, new_volume) = match play::play(&path, opts) {
            Ok(result) => result,
            // A broken file in a folder should not end the session.
            Err(e) if list.len() > 1 => {
                eprintln!("fpv: {path}: {e}");
                (Outcome::Next, volume)
            }
            Err(e) => return Err(e),
        };
        volume = new_volume;
        index = match outcome {
            Outcome::Quit => return Ok(()),
            // Reaching the end moves on only through a list the user
            // spelled out; a single opened file just ends.
            Outcome::Ended if !explicit_list => return Ok(()),
            Outcome::Ended | Outcome::Next if index + 1 < list.len() => index + 1,
            Outcome::Ended | Outcome::Next => return Ok(()),
            Outcome::Previous => index.saturating_sub(1),
        };
    }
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

/// Print a marker line right away. Flushed so the harness can timestamp it;
/// errors ignored so a reader that went away (`| head`) does not crash us.
pub(crate) fn say(line: std::fmt::Arguments) {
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
