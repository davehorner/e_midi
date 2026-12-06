//! Portable embedded-song timelines, native MIDI playback, and Web Audio.
#[cfg(all(feature = "web", target_family = "wasm"))]
pub mod browser;
#[cfg(feature = "native")]
mod native;
pub mod portable;
#[cfg(feature = "native")]
use native::tui;
#[cfg(feature = "native")]
pub use native::*;
