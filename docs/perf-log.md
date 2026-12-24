# Performance log

Every optimization gets an entry: what changed, the number before, the
number after, how it was measured. Newest first.

## 2026-12-24 — opening neighbours ahead of time

Change: the previous and next files are opened in the background and the
window is reused. Measured with `fpv FILE --stats --script "2.5:n 5:p 7.5:n 9:q"`
on a 4K AV1 clip and its folder neighbours, debug build, system load ~2.

| | switch 1 (next) | switch 2 (previous) | switch 3 (next) |
|---|---:|---:|---:|
| before (`--no-preload`) | 87 ms | 146 ms | 65 ms |
| after (default) | 9 ms | 27 ms | 3 ms |

"Switch" is key press to the new file's first picture on screen. Cost: each
warm neighbour holds an open decoder and up to 4 decoded pictures in memory.

## 2026-12-24 — sound, sync and seek: fpv vs mpv-fast (NOISY, to be re-run)

First run with sound. `fpv-bench --only mpv-fast,fpv --length 10`, debug
build of fpv, **system load 14-16**, so again direction only.

| clip | metric | mpv-fast | fpv |
|---|---|---:|---:|
| av1-1080p60 | first frame ms | 1897 | 692 |
| | seek median / worst ms | 801 / 1045 | 366 / 600 |
| | audio gaps | 1 | 1 |
| | dropped pictures | 115 | 42 |
| av1-2160p24-hi | first frame ms | 1925 | 1169 |
| | seek median / worst ms | 1326 / 5397 | 288 / 392 |
| | audio gaps | 8 | 0 |
| | peak memory MB | 468 | 335 |

Found by this run: on the 4K clip fpv's picture slid 8.5 s behind the sound,
because the starved decoder never had a newer picture to drop to. Fixed the
same day with the catch-up jump (see `how-it-works/audio.md`); a re-run of
4K60 under the same load kept the gap near 1 s with `catch_ups=2`.

fpv's seek numbers are for landing on a keyframe (what the arrow keys do),
mpv's default is the same kind of seek.

## 2026-12-24 — first picture: fpv vs mpv (NOISY, to be re-run)

Not an optimization; first end-to-end comparison. `fpv-bench --only
mpv-default,mpv-fast,fpv --length 10`, debug build of fpv. **System load was
10 to 33 during this run** (other work on the machine), so every player was
starved and absolute numbers are meaningless. Kept only as a rough sign of
direction; must be repeated on an idle machine before drawing conclusions.

| clip | first frame ms: mpv-default / mpv-fast / fpv | dropped of ~600 (240 for 24 fps): same order | fpv show_ms_avg |
|---|---|---|---:|
| av1-1080p60 | 3233 / 2416 / **812** | 442 / 93 / 56 | 2.7 |
| av1-1440p60 | 2627 / 3559 / **1322** | 357 / 0 / 142 | 7.8 |
| av1-2160p24-hi | 3158 / 2815 / **778** | 130 / 0 / 70 | 12 |
| av1-2160p60 | 1763 / 4201 / **1076** | 414 / 356 / 232 | 17 |

What it suggests, to confirm on an idle machine:

- fpv reaches the first frame 2-4x sooner than mpv under the same conditions.
- fpv uses ~30% less memory (315 MB vs 455 MB at 4K).
- `show_ms_avg` (upload + draw + present) grows with picture size: ~3 ms at
  1080p, ~17 ms at 4K under load. At 60 fps a frame lasts 16.7 ms, so the
  upload copy is the first suspect for 4K60 and the subject of M2c.
- fpv has no sound yet, so it does less work than mpv here. Not a fair
  smoothness comparison until M3.

## 2026-12-24 — baseline: fpv-decode vs the ffmpeg tool

Not an optimization; the starting point. `fpv-bench --only ffmpeg-decode,fpv-decode`,
8 s per clip, debug build. **Machine was busy (load ~13)**, so only the
side-by-side comparison means anything, not the absolute speeds.

| clip | ffmpeg decode_fps | fpv decode_fps | fpv open_ms | fpv first_decoded_ms |
|---|---:|---:|---:|---:|
| av1-1080p60 | 111 | 174 | 5.3 | 228 |
| av1-2160p24-hi | 18 | 30 | 4.9 | 262 |

Reading: our layer over FFmpeg costs nothing measurable. Opening the file is
~5 ms. But the first picture takes ~220 ms more, which would eat most of the
300 ms first-frame budget. **To investigate in M2b:** how much of that is
program start-up (loading FFmpeg's libraries), and how much is the decoder
waiting to fill its threads before releasing the first picture.
