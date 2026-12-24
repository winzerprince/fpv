//! Playback decisions as pure functions of numbers. Nothing here touches a
//! clock, a file, a screen or a thread, so every rule can be unit-tested.

pub mod clock;
pub mod pacing;
