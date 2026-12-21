//! Portable embedded-song timelines, native MIDI playback, and Web Audio.
pub mod arrangement;
#[cfg(all(feature = "audio", not(target_family = "wasm")))]
pub mod audio;
#[cfg(all(feature = "audio-ipc", not(target_family = "wasm")))]
mod audio_ipc;
#[cfg(all(feature = "network", not(target_family = "wasm")))]
pub mod ble_bridge;
#[cfg(all(feature = "web", target_family = "wasm"))]
pub mod browser;
#[cfg(all(feature = "network", not(target_arch = "wasm32")))]
pub mod follower_transport;
pub mod metering;
#[cfg(feature = "native")]
mod native;
#[cfg(all(feature = "network", not(target_family = "wasm")))]
pub mod network;
#[cfg(all(feature = "network", not(target_family = "wasm")))]
pub mod peer_transport;
pub mod portable;
#[cfg(feature = "native")]
use native::tui;
#[cfg(feature = "native")]
pub use native::*;

#[cfg(all(feature = "network", not(target_family = "wasm")))]
mod browser_gateway;
#[cfg(all(feature = "web-network", target_family = "wasm"))]
mod browser_session;
#[cfg(any(feature = "network", feature = "web-network"))]
pub mod session;
#[cfg(any(feature = "network", feature = "web-network"))]
pub mod session_codec;
#[cfg(any(feature = "network", feature = "web-network"))]
pub mod ble_codec {
    pub use crate::session_codec::{
        WirePacket as BlePacket, WireTransportRequest as BleTransportRequest,
    };
}

#[cfg(any(feature = "audio", all(feature = "web", target_family = "wasm")))]
mod cue;
/// Optional Pure Data backend. Enabling this feature does not select it.
#[cfg(feature = "pd")]
pub mod pd;

#[cfg(all(feature = "network", not(target_family = "wasm")))]
mod relay;
