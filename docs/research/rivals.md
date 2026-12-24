# How mpv and VLC do on real files (Phase 0)

Measured 2026-12-24 with `fpv-bench` (see [how it works](../how-it-works/bench.md)).

## Test machine

Deliberately weak, which is the point: laptop, Intel Skylake-U (2 cores / 4
threads), Intel HD 520 graphics, 1366x768 screen, Fedora 43, Wayland,
PipeWire. mpv 0.40, VLC 3.0.23, FFmpeg 7.1, dav1d 1.5.

The graphics chip **cannot decode AV1 in hardware**, so every AV1 clip is
decoded on the CPU by every player.

## Players compared

| Name | What it is |
|---|---|
| `ffmpeg-decode` | not a player: decode only, no window, no sound, as fast as possible. The speed limit of this machine. |
| `mpv-default` | mpv with no config |
| `mpv-hwdec` | mpv `--hwdec=auto` |
| `mpv-fast` | mpv `--hwdec=auto --profile=fast` (cheaper picture scaling) |
| `vlc` | VLC with no config |

## What we learned

### 1. The decoder is fast enough. The players still drop frames.

`decode_speed_x` is above 1 on every clip (1.4x to 9.6x real time), so the
machine *can* decode all of them in time. Yet in 15 seconds of playback:

| clip | frames in 15 s | mpv-default dropped | vlc dropped | mpv-fast dropped |
|---|---:|---:|---:|---:|
| av1-1440p60 | 900 | 165 | 113 | 2 |
| av1-2160p60 | 900 | 656 | 452 | 36 |
| av1-2160p24-hi | 360 | 89 | 0 | 0 |

mpv with default settings loses **73% of frames** on 4K60 although decoding
runs 1.4x faster than needed. The only difference between `mpv-default` and
`mpv-fast` is how the picture is scaled and drawn. So the loss is in the
**drawing stage**: mpv's default high-quality scaler is too heavy for this
GPU, and its cost also steals CPU from the decoder.

**For fpv:** the cheapest correct path from decoded picture to screen must be
the default, and quality extras must switch off by themselves when frames
start arriving late. This confirms the plan's core bet (pipeline, not codec).

### 2. Opening a file takes over a second in mpv

`first_frame_ms`: mpv 1.0–1.6 s on every clip, even small 1080p VP9. VLC
0.5–1.0 s. Decode speed cannot explain it (a 1080p frame decodes in ~4 ms);
the time goes to start-up work before the first frame.

**Target for fpv: first frame under 300 ms** on these clips.

### 3. Seeking in 4K AV1 takes 1–4 seconds

mpv `seek_median_ms`: ~150–370 ms at 1080p, ~900 ms at 1440p60, 0.9–2.3 s at
4K, worst case 3.9 s. After a jump the player must decode from the previous
keyframe, and nothing is shown until that is done.

**Target for fpv:** show *something* fast (nearest keyframe picture) within
300 ms, then catch up to the exact spot.

### 4. Audio and video drift apart under load, and audio does cut

Worst audio-video drift reached 351 ms (`mpv-default`, 4K24 high bitrate) and
740 ms (`mpv-hwdec`, 4K60). The same `mpv-default` run logged 2 audio
underruns — the audible "cut". Drift over ~80 ms is visible as bad lip-sync.

**Target for fpv:** zero underruns and drift under 40 ms on all eight clips.

### 5. Asking for hardware decoding can make things worse

On AV1, `--hwdec=auto` tries the GPU, fails, and falls back: first frame is
up to 400 ms slower and drops are often higher than plain default. On VP9
(which this GPU should support) CPU use did not fall (29% vs 30%), so it is
not clear mpv used the GPU at all — **open question for M2**.

**For fpv:** know what the GPU supports before trying, never probe-and-fail
on the playback path.

### 6. Hangs happen

- VLC hung (over 30 s, no picture) while opening the 8.5 GB MP4 from the start.
- mpv `--hwdec=auto` hung once in a 4-second trial run on 1440p60 (not
  reproduced in 3 further tries).

### 7. Memory

At 4K mpv peaks around 450 MB, VLC around 210 MB, decode alone 280 MB.

## Targets for fpv, from these numbers

| Measure | Best rival today | fpv target |
|---|---|---|
| first frame, any clip | 525–958 ms (VLC) | < 300 ms |
| dropped frames, 4K60 AV1, 15 s | 36 (mpv-fast) | < 10 |
| dropped frames, all other clips | 0–2 (mpv-fast) | 0 |
| audio underruns | 0 (mpv-fast, VLC) | 0, always |
| worst A/V drift | 19 ms (mpv-fast, 4K60) | < 40 ms |
| seek to first picture, 4K | 0.7–2.1 s median | < 300 ms (keyframe preview) |
| peak memory, 4K | 210 MB (VLC) | < 300 MB |

Note that a well-configured mpv (`mpv-fast`) is already close on smoothness.
fpv has to win clearly on startup, seeking and folder browsing, and match
`mpv-fast` on smoothness **without the user configuring anything**.

## How far to trust this

- **System load was not recorded for this run.** Later we saw this machine
  swing 3–5x in decode speed when other programs were busy. The harness now
  records load before every clip and warns; this report should be re-run on
  an idle machine before its absolute numbers are relied on. Comparisons
  *within* one clip were taken minutes apart and are more trustworthy.
- One run per test, 15 seconds each, on a desktop that was otherwise idle but
  not isolated. Treat differences under ~20% as noise.
- Windowed playback on a 1366x768 screen, so 4K is scaled down. Fullscreen may differ.
- VLC's drop numbers are counts of its log complaints, not exact frame counts.
- VLC seek time is not measured.
- `decode_speed_x` includes ffmpeg's own start-up time, so real decode speed is slightly higher.
- The clip aliased `vp9-1080p24-4h-5GB` and the 8 GB clip test "very long file" behaviour.

## Full results

### vp9-1080p30

vp9 1920x1080 at 30 fps, 1167 s long

| metric | ffmpeg-decode | mpv-default | mpv-hwdec | mpv-fast | vlc |
|---|---:|---:|---:|---:|---:|
| decode_fps | 266 | – | – | – | – |
| decode_speed_x | 8.86 | – | – | – | – |
| cpu_pct | 161 | 29 | 30 | 23 | 22 |
| peak_rss_mb | 101 | 187 | 194 | 193 | 132 |
| first_frame_ms | – | 1250 | 1249 | 1197 | 623 |
| dropped_at_display | – | 0 | 0 | 0 | 0 |
| dropped_at_decoder | – | 0 | 0 | 0 | 0 |
| mistimed_frames | – | 0 | 0 | 0 | – |
| delayed_frames | – | 0 | 0 | 0 | 0 |
| worst_av_drift_ms | – | 0 | 0 | 0 | – |
| audio_underruns | – | 0 | 0 | 0 | 0 |
| seek_median_ms | – | 277 | 157 | 144 | – |
| seek_worst_ms | – | 485 | 428 | 342 | – |

### av1-1080p60

av1 1920x1080 at 60 fps, 1174 s long

| metric | ffmpeg-decode | mpv-default | mpv-hwdec | mpv-fast | vlc |
|---|---:|---:|---:|---:|---:|
| decode_fps | 268 | – | – | – | – |
| decode_speed_x | 4.47 | – | – | – | – |
| cpu_pct | 239 | 97 | 104 | 68 | 61 |
| peak_rss_mb | 119 | 268 | 265 | 261 | 144 |
| first_frame_ms | – | 1056 | 1449 | 1041 | 560 |
| dropped_at_display | – | 4 | 13 | 0 | 84 |
| dropped_at_decoder | – | 0 | 0 | 0 | 0 |
| mistimed_frames | – | 0 | 0 | 0 | – |
| delayed_frames | – | 0 | 0 | 0 | 804 |
| worst_av_drift_ms | – | 0.10 | 0.10 | 0 | – |
| audio_underruns | – | 0 | 0 | 0 | 0 |
| seek_median_ms | – | 373 | 286 | 327 | – |
| seek_worst_ms | – | 564 | 476 | 460 | – |

### av1-1440p60

av1 2560x1440 at 60 fps, 440 s long

| metric | ffmpeg-decode | mpv-default | mpv-hwdec | mpv-fast | vlc |
|---|---:|---:|---:|---:|---:|
| decode_fps | 217 | – | – | – | – |
| decode_speed_x | 3.61 | – | – | – | – |
| cpu_pct | 303 | 165 | 178 | 105 | 85 |
| peak_rss_mb | 167 | 315 | 319 | 319 | 164 |
| first_frame_ms | – | 1178 | 1300 | 1113 | 586 |
| dropped_at_display | – | 165 | 205 | 2 | 113 |
| dropped_at_decoder | – | 0 | 0 | 0 | 0 |
| mistimed_frames | – | 0 | 0 | 0 | – |
| delayed_frames | – | 0 | 0 | 0 | 757 |
| worst_av_drift_ms | – | 45 | 50 | 6.30 | – |
| audio_underruns | – | 0 | 0 | 0 | 0 |
| seek_median_ms | – | 889 | 933 | 780 | – |
| seek_worst_ms | – | 1000 | 982 | 1082 | – |

### av1-2160p24-hi

av1 3840x2160 at 24 fps, 1965 s long

| metric | ffmpeg-decode | mpv-default | mpv-hwdec | mpv-fast | vlc |
|---|---:|---:|---:|---:|---:|
| decode_fps | 37 | – | – | – | – |
| decode_speed_x | 1.53 | – | – | – | – |
| cpu_pct | 324 | 259 | 273 | 201 | 188 |
| peak_rss_mb | 287 | 464 | 456 | 456 | 222 |
| first_frame_ms | – | 1427 | 1620 | 1243 | 958 |
| dropped_at_display | – | 89 | 0 | 0 | 0 |
| dropped_at_decoder | – | 0 | 0 | 0 | 0 |
| mistimed_frames | – | 0 | 0 | 0 | – |
| delayed_frames | – | 0 | 0 | 0 | 0 |
| worst_av_drift_ms | – | 351 | 100 | 0.60 | – |
| audio_underruns | – | 2 | 0 | 0 | 0 |
| seek_median_ms | – | 923 | 912 | 702 | – |
| seek_worst_ms | – | 2044 | 1996 | 2013 | – |

### av1-2160p30

av1 3840x2160 at 30 fps, 2754 s long

| metric | ffmpeg-decode | mpv-default | mpv-hwdec | mpv-fast | vlc |
|---|---:|---:|---:|---:|---:|
| decode_fps | 72 | – | – | – | – |
| decode_speed_x | 2.41 | – | – | – | – |
| cpu_pct | 300 | 221 | 193 | 132 | 121 |
| peak_rss_mb | 279 | 451 | 455 | 442 | 210 |
| first_frame_ms | – | 1386 | 1472 | 1194 | 525 |
| dropped_at_display | – | 0 | 84 | 0 | 3 |
| dropped_at_decoder | – | 0 | 0 | 0 | 0 |
| mistimed_frames | – | 0 | 0 | 0 | – |
| delayed_frames | – | 0 | 0 | 0 | 1 |
| worst_av_drift_ms | – | 122 | 37 | 0 | – |
| audio_underruns | – | 0 | 0 | 0 | 0 |
| seek_median_ms | – | 1226 | 1004 | 855 | – |
| seek_worst_ms | – | 2712 | 1857 | 1614 | – |

### av1-2160p60

av1 3840x2160 at 60 fps, 943 s long

| metric | ffmpeg-decode | mpv-default | mpv-hwdec | mpv-fast | vlc |
|---|---:|---:|---:|---:|---:|
| decode_fps | 86 | – | – | – | – |
| decode_speed_x | 1.43 | – | – | – | – |
| cpu_pct | 308 | 272 | 227 | 229 | 197 |
| peak_rss_mb | 274 | 456 | 460 | 460 | 207 |
| first_frame_ms | – | 1332 | 1439 | 1163 | 562 |
| dropped_at_display | – | 656 | 704 | 36 | 452 |
| dropped_at_decoder | – | 0 | 0 | 0 | 0 |
| mistimed_frames | – | 0 | 0 | 0 | – |
| delayed_frames | – | 0 | 0 | 0 | 449 |
| worst_av_drift_ms | – | 103 | 740 | 19 | – |
| audio_underruns | – | 0 | 0 | 0 | 0 |
| seek_median_ms | – | 2267 | 2261 | 2129 | – |
| seek_worst_ms | – | 3863 | 3668 | 3556 | – |

### av1-2160p24-5h-8GB

av1 3840x2160 at 24 fps, 17117 s long

| metric | ffmpeg-decode | mpv-default | mpv-hwdec | mpv-fast | vlc |
|---|---:|---:|---:|---:|---:|
| decode_fps | 65 | – | – | – | – |
| decode_speed_x | 2.69 | – | – | – | – |
| cpu_pct | 320 | 222 | 203 | 126 | 71 |
| peak_rss_mb | 284 | 448 | 452 | 450 | 215 |
| first_frame_ms | – | 1339 | 1469 | 1379 | – |
| dropped_at_display | – | 36 | 55 | 0 | 5 |
| dropped_at_decoder | – | 0 | 0 | 0 | 0 |
| mistimed_frames | – | 0 | 0 | 0 | – |
| delayed_frames | – | 0 | 0 | 0 | 0 |
| worst_av_drift_ms | – | 0 | 0 | 0 | – |
| audio_underruns | – | 0 | 0 | 0 | 0 |
| seek_median_ms | – | 1580 | 1565 | 1810 | – |
| seek_worst_ms | – | 2158 | 2670 | 2457 | – |

### vp9-1080p24-4h-5GB

vp9 1920x1080 at 24 fps, 16326 s long

| metric | ffmpeg-decode | mpv-default | mpv-hwdec | mpv-fast | vlc |
|---|---:|---:|---:|---:|---:|
| decode_fps | 230 | – | – | – | – |
| decode_speed_x | 9.58 | – | – | – | – |
| cpu_pct | 165 | 27 | 27 | 23 | 19 |
| peak_rss_mb | 101 | 188 | 194 | 194 | 131 |
| first_frame_ms | – | 1015 | 1026 | 910 | 566 |
| dropped_at_display | – | 0 | 0 | 0 | 0 |
| dropped_at_decoder | – | 0 | 0 | 0 | 0 |
| mistimed_frames | – | 0 | 0 | 0 | – |
| delayed_frames | – | 0 | 0 | 0 | 0 |
| worst_av_drift_ms | – | 25 | 31 | 20 | – |
| audio_underruns | – | 0 | 0 | 0 | 0 |
| seek_median_ms | – | 345 | 294 | 283 | – |
| seek_worst_ms | – | 475 | 391 | 377 | – |

