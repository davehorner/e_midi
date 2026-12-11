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
#[cfg(test)]
pub(crate) fn hash(bytes: &[u8]) -> String {
    let mut digest = Sha256::new();
    digest.update(bytes);
    #[cfg(feature = "pd")]
    if crate::pd::catalog()
        .songs
        .iter()
        .any(|song| song.timeline == bytes)
    {
        digest.update(crate::pd::catalog().asset_hash);
    }
    digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
pub(crate) fn catalog() -> String {
    let mut h = Sha256::new();
    h.update(b"e_midi-embedded-pd-assignment-v1");
    #[cfg(feature = "pd")]
    h.update(crate::pd::catalog().asset_hash);
    for s in embedded_songs() {
        h.update((s.bytes.len() as u64).to_le_bytes());
        h.update(s.bytes);
    }
    h.finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
pub(crate) fn song_hash(index: usize) -> Option<String> {
    let song = crate::portable::playback_song(index)?;
    let mut digest = Sha256::new();
    digest.update(song.bytes);
    #[cfg(feature = "pd")]
    if song.format() == crate::portable::SongFormat::PureData {
        digest.update(crate::pd::ASSET_HASH);
    }
    Some(
        digest
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    )
}

/// Follower-only phase correction. Error is local minus host, in milliseconds.
/// A five-report median rejects isolated jitter; rate changes are pitch-independent.
#[cfg(not(target_family = "wasm"))]
#[derive(Default, Debug)]
pub(crate) struct DriftSlew {
    errors: [f64; 5],
    count: usize,
    next: usize,
    age: f64,
    adjustment: f64,
    target: f64,
}
#[cfg(not(target_family = "wasm"))]
impl DriftSlew {
    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }
    pub(crate) fn factor(&self) -> f64 {
        1. + self.adjustment
    }
    pub(crate) fn observe(&mut self, error_ms: f64) {
        if !error_ms.is_finite() || error_ms.abs() > 250. {
            self.count = 0;
            self.target = 0.;
            return;
        }
        self.age = 0.;
        self.errors[self.next] = error_ms;
        self.next = (self.next + 1) % 5;
        self.count = (self.count + 1).min(5);
        if self.count < 3 {
            return;
        }
        let mut sorted = self.errors;
        sorted[..self.count].sort_by(f64::total_cmp);
        let error = sorted[self.count / 2];
        let outside = (error.abs() - 2.).max(0.) * error.signum();
        self.target = (-outside / 10_000.).clamp(-0.002, 0.002);
    }
    pub(crate) fn advance(&mut self, seconds: f64) -> f64 {
        if !seconds.is_finite() || seconds < 0. {
            return self.factor();
        }
        self.age += seconds;
        if self.age > 2. {
            self.target = 0.;
            self.count = 0;
        }
        let limit = 0.001 * seconds;
        self.adjustment += (self.target - self.adjustment).clamp(-limit, limit);
        self.factor()
    }
}
#[cfg(all(test, not(target_family = "wasm")))]
mod drift_tests {
    use super::DriftSlew;
    #[test]
    fn slew_filters_outliers_bounds_rate_and_expires() {
        let mut s = DriftSlew::default();
        for e in [20., 20., -200., 20., 20.] {
            s.observe(e);
        }
        assert_eq!(s.factor(), 1.);
        assert!((s.advance(0.5) - 0.9995).abs() < 1e-10);
        for _ in 0..10 {
            s.observe(250.);
            s.advance(0.5);
            assert!(s.factor() >= 0.998);
        }
        s.advance(2.1);
        s.advance(2.1);
        assert_eq!(s.factor(), 1.);
        s.observe(f64::NAN);
        s.observe(251.);
        assert_eq!(s.advance(1.), 1.);
        s.reset();
        for _ in 0..5 {
            s.observe(-20.);
        }
        assert!(s.advance(1.) > 1.);
        s.reset();
        for _ in 0..5 {
            s.observe(1.);
        }
        assert_eq!(s.advance(1.), 1.);
    }
    #[test]
    fn steady_sample_clock_error_converges_without_position_steps() {
        for skew in [-0.0003, 0.0003] {
            let mut s = DriftSlew::default();
            let mut local = 0.;
            let mut next_report = 0.;
            for n in 0..120_000 {
                let host = n as f64 * 0.001;
                if host >= next_report {
                    s.observe((local - host) * 1000.);
                    next_report += 0.5;
                }
                let step = 0.001 * (1. + skew) * s.advance(0.001);
                assert!((0.000997..0.001003).contains(&step));
                local += step;
            }
            assert!((local - 120.).abs() < 0.007, "{skew}: {}", local - 120.);
        }
    }
}
