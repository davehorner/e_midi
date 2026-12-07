//! Shared native/browser group protocol and clock estimator.
use crate::portable::embedded_songs;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum TransportRequest {
    Play {
        index: usize,
    },
    TradeBars {
        index: usize,
    },
    Perform {
        index: usize,
        parts: [usize; 2],
        bars: u16,
    },
    Pause,
}
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Packet {
    Request {
        node: String,
        host: String,
        request: u64,
        command: TransportRequest,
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
        offset: f64,
        group: u8,
    },
    Control {
        #[serde(default)]
        target: Option<String>,
        #[serde(default)]
        position_ms: f64,
        #[serde(default)]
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
}
#[derive(Default)]
pub(crate) struct Estimate {
    pub(crate) samples: VecDeque<(f64, f64)>,
}
impl Estimate {
    pub(crate) fn observe(&mut self, t0: f64, t1: f64, t2: f64, t3: f64) {
        if ![t0, t1, t2, t3].iter().all(|n| n.is_finite()) {
            return;
        }
        let rtt = (t3 - t0) - (t2 - t1);
        if !(0. ..=500.).contains(&rtt) {
            return;
        }
        if self.samples.len() == 12 {
            self.samples.pop_front();
        }
        self.samples.push_back((rtt, ((t1 - t0) + (t2 - t3)) / 2.));
    }
    pub(crate) fn best(&self) -> Option<(f64, f64)> {
        self.samples
            .iter()
            .copied()
            .min_by(|a, b| a.0.total_cmp(&b.0))
    }
    pub(crate) fn ready(&self) -> bool {
        self.samples.len() >= 3 && self.best().is_some_and(|s| s.0 < 200.)
    }
}
pub(crate) fn hash(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
pub(crate) fn catalog() -> String {
    let mut h = Sha256::new();
    for s in embedded_songs() {
        h.update((s.bytes.len() as u64).to_le_bytes());
        h.update(s.bytes);
    }
    h.finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
