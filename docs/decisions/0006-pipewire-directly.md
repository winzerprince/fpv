# 0006 — Talk to PipeWire directly

**Decision.** Sound goes out through PipeWire's own API (`pipewire` crate),
not through ALSA or a cross-platform audio library.

**Why.** PipeWire is the sound server on current Linux desktops; other APIs
are translated to it anyway. Going direct gives the real output delay
(needed for lip-sync) and a real-time callback, with one layer less.

**What we gave up.** Systems without PipeWire get no sound (fpv still plays
the picture). Another backend can be added behind the same small interface
(`fpv_audio::open`, `Writer`, `Output`) if needed.
