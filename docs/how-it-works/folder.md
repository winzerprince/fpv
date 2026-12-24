# How folder playback and instant switching work

## What the user sees

- `fpv FOLDER` plays every video in the folder in name order, one after
  the other.
- `fpv FILE` plays that file; `n` and `p` move to the next and previous
  video in the same folder.
- Switching shows the new file's first picture within a few milliseconds.

## Name order

Names are compared ignoring letter case, and runs of digits are compared as
numbers, so `ep 2` comes before `ep 10` (`playlist::natural_cmp`).

## Why switching is fast

Three things normally make opening a file slow: creating a window, opening
and probing the file, and decoding up to the first picture. fpv removes all
three from the moment of the key press:

1. **The window is kept.** It belongs to the session (`play::Context`), not
   to a file. The old picture stays visible until the new one replaces it,
   so there is no black flash.
2. **Neighbours are opened ahead of time.** About 300 ms after a file
   starts (so its own start is not slowed down), fpv starts a video decode
   thread for the next and the previous file. Each opens its file, decodes
   until its queue of 4 pictures is full, then sleeps.
3. **Switching adopts the sleeping thread.** Its first picture is already
   decoded; the main thread only has to draw it.

Sound for the new file starts the usual way (see `audio.md`): once the first
picture is up, the audio thread is told to start at that picture's time.

## The cost

Each warm neighbour holds an open decoder and up to 4 decoded pictures. For
4K that is roughly 150-300 MB per neighbour. `--no-preload` turns it off.
Sessions that are no longer neighbours are dropped as soon as the file
changes; dropping one closes its channels, which ends its thread.

## Measuring

`FPVBENCH switch ms=...` (with `--stats`) reports key press to first
picture. `--script "2:n 4:p 6:q"` presses the keys for you.
