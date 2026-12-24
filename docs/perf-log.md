# Performance log

Every optimization gets an entry: what changed, the number before, the
number after, how it was measured. Newest first.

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
