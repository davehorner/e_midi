//! Portable embedded-song timelines, native MIDI playback, and Web Audio.
pub mod portable;
#[cfg(all(feature = "web", target_family = "wasm"))]
pub mod browser;
#[cfg(feature = "native")]
mod native;
#[cfg(feature = "native")]
pub use native::*;
#[cfg(feature = "native")]
use native::tui;
