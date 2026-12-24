# How fpv-present works

## Job

Take a decoded picture sitting in normal memory and get it onto the screen
as cheaply as possible. Phase 0 showed this is the stage where other players
lose frames on weak GPUs, so the rule here is: **do the minimum**.

## What a decoded picture looks like

Decoders do not produce RGB. They produce **YUV 4:2:0**: three separate
grids of bytes ("planes"):

- **Y**: brightness, one byte per pixel, full size;
- **U** and **V**: colour, each half the width and half the height.

A 4K picture is 3840x2160 + 2 x 1920x1080 bytes, about 12 MB.

## The steps for each picture

1. **Upload.** Copy the three planes into three GPU textures
   (`glTexSubImage2D`). Rows in memory can be longer than the picture is
   wide (padding, the "stride"); we tell the GPU the real row length so no
   repacking is needed on the CPU.
2. **Draw.** One triangle covering the window, one tiny program run by the
   GPU for every output pixel (a "shader"): read Y, U, V at that spot,
   multiply by a 3x3 matrix to get RGB. Scaling to the window size comes
   free with the read (bilinear filtering).
3. **Present.** Swap buffers: the finished image goes to the compositor,
   which shows it at the next screen refresh.

That is all. No extra passes, no high-quality scalers, no intermediate
buffers. Quality extras can be added later as options that switch off when
frames run late.

## The colour matrix

Which matrix turns YUV into RGB depends on the standard the video uses
(BT.601 for SD, BT.709 for HD) and whether brightness spans 16..235
("limited", normal) or 0..255 ("full"). `color.rs` computes the matrix on the
CPU, once per picture, as plain testable maths. If the file does not say,
we guess by size: 720 rows or more is BT.709.

## The window

`window.rs` talks to the Wayland compositor directly, with no toolkit:

- create a surface, give it the "toplevel" (normal window) role;
- ask the compositor to draw the title bar (server-side decorations);
- **EGL** connects the surface to the GPU driver and gives us an OpenGL ES 3 context;
- events from the compositor (resize, close, keys) are collected and
  returned by `Window::pump()`, which never blocks.

Presenting uses *swap interval 0*: it never waits for the screen. Timing is
decided by the pacer (`fpv-core`), not by blocking in the graphics driver.

## Checking it is correct

`fpv FILE --first-frame-only --screenshot out.ppm` saves what the window
shows. Comparing that with `ffmpeg -i FILE -frames:v 1 ref.png` is how we
confirmed orientation and colours.

## Known limits (today)

- 8-bit YUV 4:2:0 only. 10-bit and other layouts give a clear error.
- No HiDPI / fractional scaling awareness.
- Timer-based pacing; not yet aligned to the screen's refresh.
- One upload copy per picture. Whether that copy matters is measured before
  anything fancier is tried.
