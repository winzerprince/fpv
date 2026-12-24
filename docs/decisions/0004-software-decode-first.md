# 0004 — Software decoding is the main path, built first

**Decision.** fpv's first and best-tested decode path runs on the CPU.
Hardware decoding (VAAPI) is added later, per codec, only where the GPU supports it.

**Why.** The original plan put hardware decoding first. Measuring changed
that: the target machine's GPU (`vainfo`) decodes only H.264 and 8-bit HEVC,
while the videos people actually have here are AV1 and VP9 (what YouTube
serves). And Phase 0 showed the CPU decodes every test clip faster than real
time; frames were being lost after decoding, not in it.

**What we gave up.** Lower power use on H.264/HEVC files, for now.

**Consequence.** Getting decoded pictures from normal memory onto the screen
cheaply is the next thing to get right (`fpv-present`).
