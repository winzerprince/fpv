# fpv

A fast video player for Linux (Wayland). Built so that big, high-quality
videos open quickly, do not stall, and do not cut the sound, even on weak
hardware.

**Status: early but usable.** Plays picture and sound in sync, seeks, pauses,
plays folders and flips between files instantly. No subtitles, no on-screen display (status is in the
window title), 8-bit video only for now.

## Use

```sh
fpv movie.webm        # play one file
fpv ~/Videos/trip     # play every video in a folder, in name order
```

| Key | Does |
|---|---|
| space | pause / play |
| ← → | back / forward 5 seconds |
| ↓ ↑ | back / forward 1 minute |
| 9 0 | volume down / up |
| m | mute |
| n p (or PageDown PageUp) | next / previous video in the same folder |
| f | fullscreen |
| q or Esc | quit |

Open one file and `n` / `p` walk through the other videos in its folder,
handy for reviewing many clips. The files on either side are opened in the
background, so switching takes a few milliseconds (`--no-preload` turns that
off to save memory). `fpv --help` lists the options.

## Install

Needs FFmpeg, PipeWire and a Wayland desktop.

**Fedora 43, prebuilt:** download the archive from the
[releases page](https://github.com/winzerprince/fpv/releases), unpack, run
`./install.sh`. It copies `fpv` to `~/.local/bin` and adds an "Open with"
entry; no root needed.

**From source** (any distro; needs Rust, clang and the development packages
of FFmpeg, PipeWire and Wayland):

```sh
cargo build --release -p fpv
packaging/install.sh target/release/fpv
```

## Where to look

| You want to… | Read |
|---|---|
| understand the design | [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) |
| see how other players do on real files | [docs/research/rivals.md](docs/research/rivals.md) |
| know why a choice was made | [docs/decisions/](docs/decisions/) |
| learn how one part works | [docs/how-it-works/](docs/how-it-works/) |
| see measured speed over time | [docs/perf-log.md](docs/perf-log.md) |
| contribute | [CONTRIBUTING.md](CONTRIBUTING.md) |

## Measure it yourself

Needs `mpv`, `vlc` and `ffmpeg` installed.

```sh
cp bench/clips.example.tsv bench/clips.local.tsv   # then edit: your own files
cargo build --workspace
target/debug/fpv-bench run --clips bench/clips.local.tsv --out bench/out/run.csv
target/debug/fpv-bench report bench/out/run.csv
```
