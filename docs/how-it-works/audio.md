# How sound and sync work

## The rule

**Sound leads, picture follows.** A 30 ms hole in the sound is an obvious
click; a picture shown 30 ms late is invisible. So nothing is ever allowed
to make the sound wait, and the picture is timed against the sound.

## The path of a sample

```mermaid
flowchart LR
    file[(file)] --> ar[audio thread<br/>decode + convert to<br/>48 kHz stereo float]
    ar -- "ring buffer, 1 s" --> cb[PipeWire callback<br/>real-time thread]
    cb --> spk([speakers])
    cb -. "clock: which sample<br/>is playing now" .-> main[main thread<br/>picture pacing]
```

1. **Audio thread** (`play.rs`) opens the file by itself, decodes the sound
   and converts it to one fixed format (`fpv-decode/src/audio.rs`).
2. It pushes samples into a **ring buffer**: a fixed block of memory with a
   write position and a read position, safe for one writer and one reader
   without any lock.
3. The **PipeWire callback** (`fpv-audio`) is called by the sound system
   every ~10-20 ms on a real-time thread. It copies samples out of the ring.
   It must never block: no locks, no memory allocation, no file access. If
   the ring is empty it outputs silence and counts a *gap*.

## Why the file is opened twice

Video and sound each have their own reader on their own thread. They share
nothing, so a slow video decode cannot delay the sound: there is simply no
place where one waits for the other. See decision 0005.

## The audio clock

"Where are we in the video right now?" = the timestamp of the sample
currently leaving the speaker:

```
position = time of first sample
         + samples handed to the sound system / 48000
         - output delay (reported by PipeWire)
         + time since the last callback (capped at the block just delivered)
```

The cap matters: if callbacks stop, or we delivered nothing (pause, empty
ring), the clock stands still instead of running ahead of the sound. The
formula is `fpv_core::clock::audio_position`, plain maths with unit tests.

The callback writes its numbers into atomics behind a *sequence counter*:
odd while writing, even when done. The reader retries if the counter was odd
or changed, so it never sees half-updated values, and nobody ever waits.

## Pacing pictures

For the picture at the front of the queue (`fpv_core::pacing::decide`):

- its time is still ahead of the clock → wait;
- it is up to 40 ms late → show;
- later than that and a newer picture is ready → drop it;
- later than that and nothing newer is ready → show it anyway.

## Seeking, and the epoch

A seek bumps a counter, the **epoch**. Every picture and every clock reading
carries the epoch it belongs to; anything older is ignored. Steps:

1. Main thread: epoch + 1, clear the picture queue, tell the video thread.
2. Video thread jumps to a keyframe and sends its first picture.
3. Main thread shows that picture immediately, then tells the audio thread
   "start at exactly this picture's time".
4. Audio thread seeks, asks the callback to empty the ring, publishes the
   new start time under the new epoch. The clock is valid again and normal
   pacing resumes.

Because sound restarts at the keyframe the picture landed on, both begin
together and nothing has to catch up.

## When things go wrong

- **Decoder too slow** (picture over 1 s behind): the video thread jumps to
  the next keyframe ahead of the sound; the sound plays on. Shown as
  `catch_ups` in the stats.
- **Sound system stops answering** (clock frozen 1.5 s): switch to a
  stopwatch clock and keep playing silently.
- **File has no sound, or PipeWire is not there**: stopwatch clock from the start.

## Developer tools

- `fpv FILE --debug` prints queue, clock and audio state twice a second.
- `fpv FILE --script '2:right 4:space 6:q'` presses keys by itself.
- `FPVBENCH seek ms=...` lines report how long each seek took to show a picture.
