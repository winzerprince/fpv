# Working on fpv

## Branches

- `main` — releases only. Always works.
- `dev` — where finished work is collected.
- Anything else — one branch per piece of work, opened as a pull request into `dev`.

A release is a pull request from `dev` into `main` plus a version tag. We
release after a meaningful feature, not after every change, to keep CI use low.

## Rules of the road

1. **Test first.** Write the failing test, then the code. Pure logic (clocks,
   queues, parsers) must be testable without a screen, sound card or video file.
2. **Measure before optimizing.** A speed-up needs a before and after number
   from `fpv-bench`, written into `docs/perf-log.md`. No number, no optimization.
3. **Heavy builds run in CI**, not on your laptop. Locally: `cargo check` and
   `cargo test`. Release builds, packaging and long benchmarks belong to GitHub Actions.
4. **`unsafe` is forbidden by default** (workspace lint). A crate that must talk
   to C opts out explicitly, and every `unsafe` block gets a comment saying
   why it is sound.
5. **Explain the why.** Comments say why the code is the way it is. Each
   design choice gets a short file in `docs/decisions/`. When the shape of the
   system changes, update `docs/ARCHITECTURE.md` in the same pull request.
6. **Add only what is needed now.** No dependency, crate, option or abstraction
   without a present use.

## Before opening a pull request

```sh
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

CI runs the same three commands. Docs-only changes skip CI.

## Private data

Benchmark clip lists (`bench/clips.local.tsv`) and raw results (`bench/out/`)
are git-ignored. Reports use aliases, never real file names.
