//! fpv-bench: run video players on real clips and record numbers.
//!
//! The harness treats every player as a black box that prints text. It
//! timestamps each line as it arrives and looks for known markers. Players we
//! control (mpv through a Lua script, later fpv itself) print lines starting
//! with `FPVBENCH`; for players we cannot script (VLC) we match their own log
//! lines. See `docs/how-it-works/bench.md`.

pub mod manifest;
pub mod markers;
pub mod players;
pub mod probe;
pub mod procstat;
pub mod report;
pub mod runner;
pub mod stats;
