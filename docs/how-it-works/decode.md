# How fpv-decode works

## What it does

Give it a file path; ask it for pictures one at a time.

```rust
let mut reader = VideoReader::open("movie.webm")?;
while let Some(frame) = reader.next_frame()? {
    // frame.pts_s() = when to show it, in seconds
}
```

## The three steps inside

1. **Demux.** A video file is a container (WebM, MP4, MKV) holding several
   streams cut into small *packets*: video, audio, subtitles, interleaved.
   Demuxing means reading the file and handing out the packets of the stream
   we want. Other streams' packets are skipped for now.
2. **Decode.** Each video packet is compressed. The decoder turns packets
   into pictures. This is where almost all CPU time goes.
3. **Timestamps.** Each picture carries a time in the stream's own unit (the
   *time base*, e.g. 1/1000 s). We convert to seconds.

FFmpeg does steps 1 and 2. For AV1 it uses dav1d, the fastest software AV1 decoder.

## Send and receive

FFmpeg decoding is a conversation: *send* a packet, *receive* pictures. One
packet can produce none (the decoder needs more data), one, or several.
`next_frame` therefore loops: try to receive; on "feed me" send one more
packet; at the end of the file tell the decoder so it releases the pictures
it still holds.

## Seeking and keyframes

Most pictures are stored as "what changed since earlier pictures". Only
*keyframes* are stored whole, so decoding can only begin at a keyframe.
`seek(t)` jumps to the keyframe at or before `t`. YouTube AV1 files have a
keyframe roughly every 5 seconds, which is why exact seeks in 4K are slow:
up to 5 seconds of video must be decoded and thrown away.

## Threads

The decoder uses all CPU threads internally ("frame threading": several
pictures are decoded at once). `fpv-decode` itself starts no threads; the
caller decides which thread it runs on.

## Measuring it

`fpv decode-bench FILE` decodes with no window and prints markers.
`fpv-bench` runs it as the player `fpv-decode`, next to `ffmpeg-decode`, so
we can check our layer adds no cost over plain FFmpeg.
