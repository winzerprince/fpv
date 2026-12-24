# Architecture

Living document. Update it in the same pull request that changes the system.

## What exists today

```
fpv/
├── crates/
│   ├── fpv-bench/     measuring tool (see how-it-works/bench.md)
│   ├── fpv-core/      pure logic: frame pacing (when to show / wait / drop)
│   ├── fpv-decode/    file → decoded pictures (see how-it-works/decode.md)
│   ├── fpv-present/   pictures → Wayland window via OpenGL ES (see how-it-works/present.md)
│   └── fpv/           the program: `fpv FILE` plays (picture only), `fpv decode-bench`
├── bench/             clip list template; private lists and results stay local
├── docs/
└── .github/workflows/ CI: format, lint, test
```

### How a picture travels today

```mermaid
flowchart LR
    subgraph decode thread
      file[(file)] --> reader[fpv-decode<br/>VideoReader]
    end
    reader -- "queue, max 4 pictures" --> pacer
    subgraph main thread
      pacer[fpv-core Pacer<br/>show / wait / drop] --> win[fpv-present Window<br/>upload 3 planes, draw, present]
    end
    win --> comp([compositor → screen])
```

- The decode thread blocks when the queue is full, so decoding never runs far ahead.
- The main thread never blocks for long: it naps at most 5 ms, so the window stays responsive.
- With no sound yet, the clock is simply "time since the first picture".

There is no sound yet. Everything below is the **plan**, and each part gets
built only when a milestone needs it.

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

## Planned parts

| Crate | Job | Notes |
|---|---|---|
| `fpv-core` | **exists (pacing).** clock, A/V sync decisions, playback state | pure logic, no I/O, fully unit-tested |
| `fpv-decode` | **exists.** file → packets → pictures | FFmpeg; software decode first (see decision 0004); will be split into a demux thread and a decode thread when audio arrives |
| `fpv-audio` | sound out | PipeWire; real-time thread; lock-free ring buffer; **is the master clock** |
| `fpv-present` | **exists.** pictures → screen | Wayland-native, OpenGL ES 3. Still to do: timing from compositor feedback instead of timers |
| `fpv-trace` | per-frame timestamps at every stage | always on, cheap; makes bottlenecks visible |
| `fpv` | the program: CLI, keys, on-screen display | |

Why these choices: see `docs/decisions/`.

## How we find bottlenecks

1. `fpv-bench` runs any player on a clip and reports first-frame time, dropped
   frames, seek time, CPU and memory. fpv will speak the same marker protocol,
   so it is measured exactly like its rivals.
2. `fpv-trace` (planned) records when each frame entered and left each stage.
   A late frame then points at the stage that held it.
