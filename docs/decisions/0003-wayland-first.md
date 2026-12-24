# 0003 — Linux on Wayland first

**Decision.** The first target is Linux with a Wayland compositor. X11 and
other systems come later.

**Why.** Wayland tells the application exactly when each frame reached the
screen (presentation feedback) and can show video buffers without copying.
Both matter for smooth playback. Supporting several window systems from day
one would spread the effort thin before anything works well.
