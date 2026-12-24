# Architecture

Living document. Update it in the same pull request that changes the system.

## What exists today

```
fpv/
├── crates/
│   ├── fpv-bench/     measuring tool (see how-it-works/bench.md)
│   ├── fpv-decode/    file → decoded pictures (see how-it-works/decode.md)
│   └── fpv/           the program; so far only `fpv decode-bench`
├── bench/             clip list template; private lists and results stay local
├── docs/
└── .github/workflows/ CI: format, lint, test
```

There is no window and no sound yet. Everything below is the **plan**, and
each part gets built only when a milestone needs it.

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
| `fpv-core` | clock, A/V sync decisions, playback state | pure logic, no I/O, fully unit-tested |
| `fpv-decode` | **exists.** file → packets → pictures | FFmpeg; software decode first (see decision 0004); will be split into a demux thread and a decode thread when audio arrives |
| `fpv-audio` | sound out | PipeWire; real-time thread; lock-free ring buffer; **is the master clock** |
| `fpv-present` | pictures → screen | Wayland-native; timing from compositor feedback, not sleep guesses |
| `fpv-trace` | per-frame timestamps at every stage | always on, cheap; makes bottlenecks visible |
| `fpv` | the program: CLI, keys, on-screen display | |

Why these choices: see `docs/decisions/`.

## How we find bottlenecks

1. `fpv-bench` runs any player on a clip and reports first-frame time, dropped
   frames, seek time, CPU and memory. fpv will speak the same marker protocol,
   so it is measured exactly like its rivals.
2. `fpv-trace` (planned) records when each frame entered and left each stage.
   A late frame then points at the stage that held it.
