//! Type definitions for IPC communication
//!
//! All types used in inter-process communication must be serializable
//! and designed for lock-free, zero-copy transmission.

// use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// Unique identifier for events
pub type EventId = u64;

/// Generate a unique event ID based on timestamp and sequence
pub fn generate_event_id() -> EventId {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as u64
}

/// Application identifier in the e_* ecosystem
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum AppId {
    EMidi,
    EGrid,
    StateServer,
    Demo05, // Added for event listener demo
    #[default]
    Unknown,
}

/// Window state information
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowState {
    pub app_id: AppId,
    pub window_id: String,
    pub title: String,
    pub focused: bool,
    pub visible: bool,
    pub position: (i32, i32),
    pub size: (u32, u32),
    pub timestamp: u64,
}

impl Default for WindowState {
    fn default() -> Self {
        Self {
            app_id: AppId::default(),
            window_id: String::new(),
            title: String::new(),
            focused: false,
            visible: true,
            position: (0, 0),
            size: (800, 600),
            timestamp: generate_event_id(),
        }
    }
}

/// MIDI playback state
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MidiPlaybackState {
    pub is_playing: bool,
    pub current_song_index: Option<usize>,
    pub current_song_name: String,
    pub progress_ms: u32,
    pub total_duration_ms: u32,
    pub tempo_bpm: u32,
    pub volume: f32,
    pub timestamp: u64,
}

impl Default for MidiPlaybackState {
    fn default() -> Self {
        Self {
            is_playing: false,
            current_song_index: None,
            current_song_name: String::new(),
            progress_ms: 0,
            total_duration_ms: 0,
            tempo_bpm: 120,
            volume: 1.0,
            timestamp: generate_event_id(),
        }
    }
}

/// MIDI song information for IPC
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcSongInfo {
    pub index: usize,
    pub name: String,
    pub filename: String,
    pub track_count: usize,
    pub default_tempo: u32,
    pub duration_ms: Option<u32>,
    pub is_dynamic: bool,
}

/// Grid state information (for future e_grid integration)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GridState {
    pub grid_id: String,
    pub cells: Vec<Vec<String>>,
    pub selected_cell: Option<(usize, usize)>,
    pub timestamp: u64,
}

impl Default for GridState {
    fn default() -> Self {
        Self {
            grid_id: String::new(),
            cells: Vec::new(),
            selected_cell: None,
            timestamp: generate_event_id(),
        }
    }
}

// Use a fixed-size array for zero-copy IPC payloads
pub const MAX_PAYLOAD_SIZE: usize = 4096;
pub type IpcPayload = [u8; MAX_PAYLOAD_SIZE];

pub type IpcResult<T> = Result<T, IpcError>;

#[derive(Debug, Clone)]
pub enum IpcError {
    NodeCreation(String),
    ServiceCreation(String),
    PublisherCreation(String),
    SubscriberCreation(String),
    SendError(String),
    ReceiveError(String),
    SerializationError(String),
    DeserializationError(String),
    PayloadTooLarge(String),
}

// v011: magic, format version, event kind, little-endian body length.
// Keep iceoryx's fixed sample layout. Never use NUL as a binary delimiter.
const HEADER: usize = 6;
const SINGLE: u8 = 1;
const BATCH: u8 = 2;

fn pack<T: serde::Serialize + ?Sized>(kind: u8, data: &T) -> IpcResult<IpcPayload> {
    let mut payload = [0; MAX_PAYLOAD_SIZE];
    payload[..4].copy_from_slice(&[b'E', b'M', 1, kind]);
    let len = postcard::to_slice(data, &mut payload[HEADER..])
        .map_err(|e| match e {
            postcard::Error::SerializeBufferFull => {
                IpcError::PayloadTooLarge("IPC sample exceeds 4096 bytes".into())
            }
            _ => IpcError::SerializationError(e.to_string()),
        })?
        .len();
    payload[4..6].copy_from_slice(&(len as u16).to_le_bytes());
    Ok(payload)
}

pub fn serialize_to_payload<T: serde::Serialize>(data: &T) -> IpcResult<IpcPayload> {
    pack(SINGLE, data)
}

pub fn serialize_batch(events: &[super::Event]) -> IpcResult<IpcPayload> {
    pack(BATCH, events)
}

pub fn deserialize_from_payload<T: serde::de::DeserializeOwned>(
    payload: &IpcPayload,
    size: usize,
) -> IpcResult<T> {
    let end = HEADER + u16::from_le_bytes([payload[4], payload[5]]) as usize;
    if size > MAX_PAYLOAD_SIZE
        || end > size
        || payload[..3] != *b"EM\x01"
        || !matches!(payload[3], SINGLE | BATCH)
    {
        return Err(IpcError::DeserializationError(
            "Invalid IPC header or length".into(),
        ));
    }
    let (value, rest) = postcard::take_from_bytes(&payload[HEADER..end])
        .map_err(|e| IpcError::DeserializationError(e.to_string()))?;
    if !rest.is_empty() {
        return Err(IpcError::DeserializationError("Trailing IPC data".into()));
    }
    Ok(value)
}

pub fn decode_events(payload: &IpcPayload) -> IpcResult<Vec<super::Event>> {
    match payload[3] {
        SINGLE => deserialize_from_payload(payload, payload.len()).map(|event| vec![event]),
        BATCH => deserialize_from_payload(payload, payload.len()),
        _ => Err(IpcError::DeserializationError(
            "Unknown IPC sample kind".into(),
        )),
    }
}

#[cfg(test)]
mod binary_tests {
    use super::*;
    use crate::ipc::Event;
    #[test]
    fn binary_single_batch_and_bad_lengths() {
        let event = Event::MidiCommandSongListRequest { timestamp: 0 };
        let mut sample = serialize_to_payload(&event).unwrap();
        assert!(matches!(
            decode_events(&sample).unwrap().as_slice(),
            [Event::MidiCommandSongListRequest { timestamp: 0 }]
        ));
        let batch = serialize_batch(&[event.clone(), event]).unwrap();
        assert_eq!(decode_events(&batch).unwrap().len(), 2);
        sample[4..6].copy_from_slice(&u16::MAX.to_le_bytes());
        assert!(decode_events(&sample).is_err());
        assert!(decode_events(&[0; MAX_PAYLOAD_SIZE]).is_err());
        assert!(serialize_to_payload(&vec![0u8; MAX_PAYLOAD_SIZE]).is_err());
    }
}
