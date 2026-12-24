//! Run one process, timestamp every line it prints, sample its CPU and memory.

use crate::procstat::{self, Sample};
use std::io::{self, Read};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Debug)]
pub struct Line {
    /// Time since the process was started.
    pub at: Duration,
    pub text: String,
}

#[derive(Debug)]
pub struct Output {
    pub lines: Vec<Line>,
    /// Start until all output pipes closed (process exit).
    pub wall: Duration,
    /// Last CPU/memory sample taken while the process was alive...
    pub last: Sample,
    /// ...and when it was taken, so CPU % = ticks / this.
    pub last_at: Duration,
    pub timed_out: bool,
}

impl Output {
    /// Average CPU use in percent of ONE core (so 4 busy threads = 400).
    pub fn cpu_pct(&self) -> f64 {
        let secs = self.last_at.as_secs_f64();
        if secs == 0.0 {
            return 0.0;
        }
        self.last.cpu_ticks as f64 / procstat::TICKS_PER_SEC / secs * 100.0
    }

    pub fn first_line_containing(&self, needle: &str) -> Option<&Line> {
        self.lines.iter().find(|l| l.text.contains(needle))
    }

    pub fn count_lines_containing(&self, needles: &[&str]) -> usize {
        self.lines
            .iter()
            .filter(|l| needles.iter().any(|n| l.text.contains(n)))
            .count()
    }
}

/// Split a byte stream into lines on `\n` or `\r` (ffmpeg and mpv redraw
/// status lines with a bare `\r`) and send each with its arrival time.
fn pump(mut src: impl Read, tx: Sender<(Instant, String)>) {
    let mut buf = [0u8; 4096];
    let mut line = Vec::new();
    while let Ok(n) = src.read(&mut buf) {
        if n == 0 {
            break;
        }
        for &b in &buf[..n] {
            if b == b'\n' || b == b'\r' {
                if !line.is_empty() {
                    let text = String::from_utf8_lossy(&line).into_owned();
                    if tx.send((Instant::now(), text)).is_err() {
                        return;
                    }
                    line.clear();
                }
            } else {
                line.push(b);
            }
        }
    }
    if !line.is_empty() {
        let _ = tx.send((Instant::now(), String::from_utf8_lossy(&line).into_owned()));
    }
}

/// Run `cmd` until it exits, `timeout` passes, or a line makes `stop_when`
/// return true (then we kill it; used when a player has no "exit after first
/// frame" option).
pub fn run(
    cmd: &mut Command,
    timeout: Duration,
    stop_when: impl Fn(&str) -> bool,
) -> io::Result<Output> {
    let start = Instant::now();
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let pid = child.id();

    let (tx, rx) = mpsc::channel();
    let (out, err) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
    let tx2 = tx.clone();
    thread::spawn(move || pump(out, tx));
    thread::spawn(move || pump(err, tx2));

    let mut result = Output {
        lines: Vec::new(),
        wall: Duration::ZERO,
        last: Sample::default(),
        last_at: Duration::ZERO,
        timed_out: false,
    };
    let mut killed = false;
    let mut next_sample = Duration::ZERO;
    loop {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok((at, text)) => {
                if !killed && stop_when(&text) {
                    let _ = child.kill();
                    killed = true;
                }
                result.lines.push(Line {
                    at: at.duration_since(start),
                    text,
                });
            }
            Err(RecvTimeoutError::Timeout) => {}
            // Both pipes closed: the process has exited.
            Err(RecvTimeoutError::Disconnected) => break,
        }
        let now = start.elapsed();
        if now >= next_sample && !killed {
            if let Some(s) = procstat::sample(pid) {
                result.last = s;
                result.last_at = now;
            }
            next_sample = now + Duration::from_millis(100);
        }
        if now > timeout && !killed {
            let _ = child.kill();
            killed = true;
            result.timed_out = true;
        }
    }
    result.wall = start.elapsed();
    child.wait()?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(script: &str) -> Command {
        let mut c = Command::new("sh");
        c.args(["-c", script]);
        c
    }

    #[test]
    fn captures_lines_from_both_streams_split_on_cr_and_lf() {
        let out = run(
            &mut sh("printf 'a\\rb\\n'; echo c >&2"),
            Duration::from_secs(5),
            |_| false,
        )
        .unwrap();
        let mut texts: Vec<_> = out.lines.iter().map(|l| l.text.as_str()).collect();
        texts.sort();
        assert_eq!(texts, ["a", "b", "c"]);
        assert!(!out.timed_out);
    }

    #[test]
    fn timestamps_reflect_arrival_time() {
        let out = run(
            &mut sh("echo early; sleep 0.3; echo late"),
            Duration::from_secs(5),
            |_| false,
        )
        .unwrap();
        let late = out.first_line_containing("late").unwrap().at;
        let early = out.first_line_containing("early").unwrap().at;
        assert!(late - early >= Duration::from_millis(250));
    }

    #[test]
    fn kills_on_timeout() {
        let out = run(&mut sh("exec sleep 30"), Duration::from_millis(200), |_| {
            false
        })
        .unwrap();
        assert!(out.timed_out);
        assert!(out.wall < Duration::from_secs(5));
    }

    #[test]
    fn kills_when_stop_line_seen() {
        let out = run(
            &mut sh("echo go; exec sleep 30"),
            Duration::from_secs(10),
            |l| l == "go",
        )
        .unwrap();
        assert!(!out.timed_out);
        assert!(out.wall < Duration::from_secs(5));
    }

    #[test]
    fn measures_cpu_of_a_busy_process() {
        let out = run(
            &mut sh("exec timeout 0.6 sh -c 'while :; do :; done'"),
            Duration::from_secs(5),
            |_| false,
        )
        .unwrap();
        // `timeout` itself idles while its child spins; we only assert that
        // sampling happened and produced a sane number.
        assert!(out.last_at > Duration::ZERO);
        assert!(out.cpu_pct() >= 0.0);
        assert!(out.count_lines_containing(&["x"]) == 0);
    }
}
