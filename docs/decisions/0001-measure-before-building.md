# 0001 — Measure rivals before writing the player

**Decision.** The first thing built is a benchmark harness, and the first
deliverable is a report on mpv and VLC, not a player.

**Why.** "mpv stalls on big files" is a feeling. To beat it we need to know
which stage is slow on which kind of file. Otherwise we risk carefully
optimizing something that was never the problem.

**What we gave up.** A few days before the first picture on screen.

**Consequence.** Every performance claim in this project must point at a
number from `fpv-bench`.
