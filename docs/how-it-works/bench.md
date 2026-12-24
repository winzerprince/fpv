# How fpv-bench works

## What it is for

Before building a player we need to know where existing players lose time,
on the files and hardware we actually care about. Later the same tool tells
us whether fpv is really better, and whether a change made things faster or slower.

## The idea

A player is treated as a black box that prints text. The harness:

1. starts the player on a clip,
2. reads every line it prints and notes **when** the line arrived,
3. samples the player's CPU time and peak memory from `/proc` ten times a second,
4. turns known lines into numbers.

Because timing is taken by the harness (not reported by the player), all
players are measured with the same stopwatch.

## Markers

Players we can script print lines like:

```
FPVBENCH first_frame
FPVBENCH stats drop_vo=3 drop_dec=0 mistimed=1 delayed=0 avsync=-0.0120
FPVBENCH seek ms=412.5
```

- **mpv** gets these from a small Lua script (`src/mpv_probe.lua`) that the
  harness loads into it.
- **VLC** cannot be scripted this way, so we match its own debug log lines
  (for example `Received first picture`, `picture is too late to be displayed`).
  That means VLC's drop counts are "times VLC complained", which is close to,
  but not exactly, a frame count. VLC seek time is not measured.
- **fpv** will print the markers itself.

## The tests

| Test | What happens | Numbers |
|---|---|---|
| startup | open the file from the start, 3 times | `first_frame_ms` (median) |
| playback | play 15 s from 40% into the file, muted but with audio running | dropped/late frames, worst audio-video drift, audio underruns, CPU %, peak memory |
| seek | 5 jumps around the file (mpv only) | `seek_median_ms`, `seek_worst_ms` |
| ffmpeg-decode | decode the same 15 s with no window, no sound, as fast as possible | `decode_fps`, `decode_speed_x` |

`decode_speed_x` is the important one for weak machines: it is decode speed
divided by the clip's frame rate. Under 1.0 means **no player on this machine
can show every frame** of that clip; near 1.0 means there is no slack for
anything else.

`cpu_pct` is relative to one core: 250 means two and a half cores busy.

## Results format

One number per line: `clip,player,metric,value`. New metrics or players need
no format change. `fpv-bench report file.csv` turns it into Markdown tables.

A test that fails or hangs leaves a **gap**, never a made-up number.

## Limits to keep in mind

- Windows open on your real desktop; other activity adds noise. Close heavy apps.
- The first startup run may read from disk, later ones from cache. We report
  the median of three.
- mpv's first-frame time is taken at its `playback-restart` event, which fires
  when the first frame is ready to show; the actual screen update can be a
  few milliseconds later.
