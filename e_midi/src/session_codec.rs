//! BLE v1 and LAN v2 use positional fields, never tagged maps or omitted options.
//! Changing a variant index or layout requires a new channel handshake.
use crate::session::{ApplicationCue, ApplicationSnapshot, Packet, TransportRequest};
use serde::{Deserialize, Serialize};

macro_rules! wire_enum {
    ($wire:ident, $session:ident, $($variant:ident $({$($field:ident : $ty:ty),* $(,)?})?),* $(,)?) => {
        #[derive(Debug, Clone, Serialize, Deserialize)]
        pub enum $wire { $($variant $({$($field: $ty),*})?),* }
        impl From<$session> for $wire {
            fn from(value: $session) -> Self {
                match value {
                    $($session::$variant $({$($field),*})? => Self::$variant $({$($field: $field.into()),*})?),*
                }
            }
        }
        impl From<$wire> for $session {
            fn from(value: $wire) -> Self {
                match value {
                    $($wire::$variant $({$($field),*})? => Self::$variant $({$($field: $field.into()),*})?),*
                }
            }
        }
    };
}
wire_enum!(
    WireTransportRequest,
    TransportRequest,
    Application { data: Vec<u8> },
    Play { index: usize },
    TradeBars { index: usize },
    Perform {
        index: usize,
        parts: [usize; 2],
        bars: u16,
    },
    Pause,
);
wire_enum!(WirePacket, Packet,
    Application {
        host: String,
        cue: ApplicationCue,
        live: bool,
        snapshot: Option<ApplicationSnapshot>,
    },
    Request {
        node: String,
        host: String,
        request: u64,
        command: WireTransportRequest,
    },
    RequestResult {
        node: String,
        host: String,
        request: u64,
        accepted: bool,
        message: String,
    },
    Leave {
        node: String,
        host: String,
    },
    Announce {
        host: String,
        catalog: String,
    },
    Ping {
        node: String,
        host: String,
        t0: f64,
    },
    Pong {
        node: String,
        host: String,
        t0: f64,
        t1: f64,
        t2: f64,
    },
    Ready {
        node: String,
        host: String,
        rtt: f64,
        delivery_ms: Option<f64>,
        application_ready: Option<u32>,
        offset: f64,
        group: u8,
    },
    Control {
        target: Option<String>,
        position_ms: f64,
        paused: bool,
        host: String,
        sequence: u64,
        at: f64,
        index: Option<usize>,
        hash: String,
        alternating: bool,
        performance: Option<crate::arrangement::Arrangement>,
    },
    Started {
        node: String,
        host: String,
        sequence: u64,
        error_ms: f64,
    },
    Progress {
        host: String,
        sequence: u64,
        position_ms: f64,
        at: f64,
        playing: bool,
    },
);

pub const MAX_FRAME: usize = 4096 + 4;

pub(crate) fn encode(packet: &Packet) -> anyhow::Result<Vec<u8>> {
    WirePacket::from(packet.clone())
        .encode()
        .map_err(anyhow::Error::msg)
}

pub(crate) fn decode(bytes: &[u8]) -> anyhow::Result<Packet> {
    WirePacket::decode(bytes)
        .map(Into::into)
        .map_err(anyhow::Error::msg)
}

impl WirePacket {
    /// Postcard body followed by a little-endian CRC32 over the body.
    pub fn encode(&self) -> Result<Vec<u8>, &'static str> {
        let mut bytes = postcard::to_allocvec(self).map_err(|_| "Invalid session packet")?;
        if bytes.len() > 4096 {
            return Err("session packet exceeds limit");
        }
        bytes.extend(crc32fast::hash(&bytes).to_le_bytes());
        Ok(bytes)
    }
    pub fn decode(bytes: &[u8]) -> Result<Self, &'static str> {
        if !(5..=MAX_FRAME).contains(&bytes.len()) {
            return Err("Invalid session length");
        }
        let (body, crc) = bytes.split_at(bytes.len() - 4);
        if crc32fast::hash(body).to_le_bytes() != crc {
            return Err("session checksum mismatch");
        }
        let (packet, tail) =
            postcard::take_from_bytes(body).map_err(|_| "Invalid session postcard")?;
        if !tail.is_empty() {
            return Err("Trailing session data");
        }
        Ok(packet)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_decoder_requires_exactly_one_checked_packet() {
        let packet = Packet::Announce {
            host: "desktop".into(),
            catalog: "piano".into(),
        };
        let mut bytes = encode(&packet).unwrap();
        assert_eq!(bytes, WirePacket::from(packet.clone()).encode().unwrap());
        assert!(decode(&serde_json::to_vec(&packet).unwrap()).is_err());
        assert!(decode(&[0; MAX_FRAME + 1]).is_err());
        bytes[1] ^= 1;
        assert!(decode(&bytes).is_err());
        bytes[1] ^= 1;
        bytes.truncate(bytes.len() - 4);
        bytes.push(0);
        bytes.extend(crc32fast::hash(&bytes).to_le_bytes());
        assert!(decode(&bytes).is_err());
    }

    #[test]
    fn shared_packets_round_trip() {
        for (index, text) in [
            (
                4,
                r#"{"type":"announce","host":"desktop","catalog":"0123456789abcdef"}"#,
            ),
            (
                5,
                r#"{"type":"ping","node":"browser","host":"desktop","t0":1234.5}"#,
            ),
            (
                7,
                r#"{"type":"ready","node":"browser","host":"desktop","rtt":12.5,"offset":-3.25,"group":1}"#,
            ),
            (
                1,
                r#"{"type":"request","node":"browser","host":"desktop","request":1,"command":{"action":"play","index":15}}"#,
            ),
            (
                0,
                r#"{"type":"application","host":"desktop","cue":{"schema":1,"value":2,"revision":3,"at":120.0}}"#,
            ),
        ] {
            let packet: Packet = serde_json::from_str(text).unwrap();
            let bytes = WirePacket::from(packet).encode().unwrap();
            assert_eq!(bytes[0], index);
            println!(
                "{index}: JSON {} bytes, Postcard with CRC {} bytes",
                text.len(),
                bytes.len()
            );
            let decoded = Packet::from(WirePacket::decode(&bytes).unwrap());
            assert_eq!(
                serde_json::to_value(decoded).unwrap(),
                serde_json::from_str::<serde_json::Value>(text).unwrap()
            );
            assert!(WirePacket::decode(&bytes[..bytes.len() - 1]).is_err());
        }
    }
}
