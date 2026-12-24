# 0002 — Use FFmpeg (and dav1d) for demuxing and decoding

**Decision.** fpv does not implement container parsing or video codecs. It
calls FFmpeg's libraries, which in turn use dav1d for AV1.

**Why.** Decoders like dav1d are tens of thousands of lines of hand-written
assembly tuned over years. We will not beat them, and a new decoder is the
most likely place for crashes and security bugs. The gains fpv can make are
around the decoder: threading, buffering, timing, and not doing needless work.

**What we gave up.** A pure-Rust build. The FFmpeg boundary needs `unsafe`
code, which we confine to the crates that wrap it.

**Revisit if** a profile shows time lost inside FFmpeg glue (not the codec
itself) that we cannot configure away.
