# fpv

A fast video player for Linux. Goal: big, high-quality videos that open
instantly, never stall, and never cut the audio — even on weak hardware.

**Status: early.** No player yet. What exists today is `fpv-bench`, the
measuring tool we use to find where other players (mpv, VLC) lose time, so
that fpv is built against real numbers instead of guesses.

## Where to look

| You want to… | Read |
|---|---|
| understand the design | [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) |
| see how other players do on real files | [docs/research/rivals.md](docs/research/rivals.md) |
| know why a choice was made | [docs/decisions/](docs/decisions/) |
| learn how one part works | [docs/how-it-works/](docs/how-it-works/) |
| contribute | [CONTRIBUTING.md](CONTRIBUTING.md) |

## Try the benchmark

Needs `mpv`, `vlc`, `ffmpeg` installed and a Rust toolchain.

```sh
cp bench/clips.example.tsv bench/clips.local.tsv   # then edit: your own files
cargo run -p fpv-bench -- run --clips bench/clips.local.tsv --out bench/out/run.csv
cargo run -p fpv-bench -- report bench/out/run.csv
```
