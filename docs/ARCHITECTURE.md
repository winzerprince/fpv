# Architecture

Living document. Update it in the same pull request that changes the system.

## What exists today

```
fpv/
├── crates/
│   ├── fpv-core/      pure logic: clocks and frame pacing. No I/O, all unit-tested
│   ├── fpv-decode/    file → decoded pictures and sound (FFmpeg underneath)
│   ├── fpv-audio/     sound → PipeWire, and the audio clock
│   ├── fpv-present/   pictures → Wayland window via OpenGL ES
│   ├── fpv/           the program: threads, controls, playlist
│   └── fpv-bench/     measuring tool for fpv and its rivals
├── packaging/         desktop entry and per-user install script
├── bench/             clip list template; private lists and results stay local
├── docs/
└── .github/workflows/ ci.yml (format, lint, test), release.yml (tagged builds)
```

### Threads and data flow

```mermaid
flowchart LR
    file[(file)]
    subgraph video thread
      vr[VideoReader]
    end
    subgraph audio thread
      ar[AudioReader]
    end
    subgraph PipeWire real-time thread
      cb[callback]
    end
    subgraph main thread
      pace[pacing<br/>show / wait / drop] --> win[Window<br/>upload, draw, present]
      keys[keys] --> pace
    end
    file --> vr -- "queue, max 4 pictures" --> pace
    file --> ar -- "ring buffer, 1 s" --> cb --> spk([speakers])
    cb -. audio clock .-> pace
    win --> comp([compositor → screen])
    keys -. "seek (epoch + 1)" .-> vr
    pace -. "start sound at this picture's time" .-> ar
```

- Audio and video never wait on each other (decision 0005).
- The window outlives files, and the previous and next files in the list are
  opened ahead of time (`how-it-works/folder.md`).
- The real-time callback never locks or allocates.
- The main thread never blocks for more than 5 ms, so keys feel instant.
- Details: `how-it-works/audio.md` (sound, clock, seeking),
  `how-it-works/present.md`, `how-it-works/decode.md`.

## The problem, in one picture

A video player is a pipeline. Each stage hands work to the next:

```mermaid
flowchart LR
    disk[(file)] --> demux[demux<br/>split file into<br/>audio + video packets]
    demux --> vdec[video decode<br/>packets → pictures]
    demux --> adec[audio decode<br/>packets → samples]
    vdec --> present[present<br/>show picture at<br/>the right moment]
    adec --> audio[audio out<br/>feed sound card]
    audio -. clock .-> present
```

Stalls and audio cuts happen when one stage waits on another: the disk is
slow, so decode starves; decode is slow, so audio (sharing a thread or a lock
with it) starves and you hear a gap. The design rule for fpv follows from that:

> **Each stage runs on its own thread, connected by fixed-size queues. Audio
> never waits for video or disk. When video cannot keep up, video drops
> frames; audio keeps playing.**

## Not built yet

| Part | Notes |
|---|---|
| on-screen display, subtitles | status currently lives in the window title |
| 10-bit / HDR pictures | clear error today |
| refresh-aligned presentation | pacing uses timers; compositor feedback would be tighter |
| hardware decoding (VAAPI) | only useful for H.264/HEVC on the target GPU (decision 0004) |
| `fpv-trace` | per-frame timestamps at every stage |

## How we find bottlenecks

1. `fpv-bench` runs any player on a clip and reports first-frame time, dropped
   frames, seek time, CPU and memory. fpv will speak the same marker protocol,
   so it is measured exactly like its rivals.
2. `fpv FILE --debug` prints queue depth, clock and audio state twice a second;
   the `FPVBENCH stats` lines carry drops, drift, audio gaps, catch-ups and
   the cost of upload + draw.
3. `fpv-trace` (planned) will record when each frame entered and left each stage.
