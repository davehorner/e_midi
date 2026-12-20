//! Shared native/browser group protocol and clock estimator.
use crate::portable::embedded_songs;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum TransportRequest {
    Application {
        data: String,
    },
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
    Application {
        host: String,
        cue: ApplicationCue,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        live: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        snapshot: Option<ApplicationSnapshot>,
    },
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
        #[serde(default, skip_serializing_if = "Option::is_none")]
        delivery_ms: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        application_ready: Option<u32>,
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
// IDs are opaque to legacy transports. Advertise support without adding a
// field to Announce/Ping, which older decoders parse with deny_unknown_fields.
pub(crate) fn participates(id: &str) -> bool {
    id.starts_with("app1-")
}
#[cfg(any(test, all(feature = "network", not(target_family = "wasm"))))]
pub(crate) fn follows_views(id: &str) -> bool {
    participates(id) || id.starts_with("view1-")
}
impl Packet {
    pub(crate) fn ready(
        node: String,
        host: String,
        group: u8,
        rtt: f64,
        offset: f64,
        delivery_ms: Option<f64>,
        application_ready: Option<u32>,
    ) -> Self {
        let extended = participates(&host);
        Self::Ready {
            node,
            host,
            group,
            rtt,
            offset,
            delivery_ms: delivery_ms.filter(|_| extended),
            application_ready: application_ready.filter(|_| extended),
        }
    }
}
/// A sample of the session clock. All fields are milliseconds.
#[derive(Debug, Clone, Copy)]
pub struct SessionClock {
    pub host_ms: f64,
    pub offset_ms: f64,
    pub rtt_ms: f64,
}

/// One retained application selection per session. A newer selection supersedes
/// any pending selection. The application owns the schema and value numbers.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct ApplicationCue {
    pub schema: u32,
    pub value: u32,
    pub revision: u64,
    pub at: f64,
}

/// Replaceable state sampled in host milliseconds for the enclosing cue revision.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ApplicationSnapshot {
    pub at: f64,
    pub data: String,
}

#[derive(Default, Clone, Debug)]
pub(crate) struct Selection {
    pub(crate) latest: Option<ApplicationCue>,
    consumed: bool,
    pub(crate) snapshot: Option<ApplicationSnapshot>,
    delivered: Option<f64>,
    control: Option<ApplicationSnapshot>,
    last_control: Option<f64>,
}
impl Selection {
    pub(crate) fn observe(&mut self, cue: ApplicationCue, now: f64) {
        if cue.at.is_finite()
            && cue.at <= now + 5000.
            && cue.revision > self.latest.map_or(0, |c| c.revision)
        {
            self.latest = Some(cue);
            self.snapshot = None;
            self.delivered = None;
            self.control = None;
            self.last_control = None;
            self.consumed = false;
        }
    }
    pub(crate) fn accept(
        &mut self,
        cue: ApplicationCue,
        snapshot: Option<ApplicationSnapshot>,
        now: f64,
        live: bool,
    ) {
        if !live {
            self.receive(cue, snapshot, now);
            return;
        }
        self.observe(cue, now);
        let Some(s) = snapshot else {
            return;
        };
        if self.latest.is_some_and(|c| {
            c.revision == cue.revision && c.schema == cue.schema && c.value == cue.value
        }) && s.at >= cue.at
            && s.at <= now + 500.
            && s.data.len() <= 3000
            && self.last_control.is_none_or(|at| at < s.at)
            && self
                .snapshot
                .as_ref()
                .is_none_or(|checkpoint| checkpoint.at < s.at)
        {
            self.last_control = Some(s.at);
            self.control = Some(s);
        }
    }
    pub(crate) fn receive(
        &mut self,
        cue: ApplicationCue,
        snapshot: Option<ApplicationSnapshot>,
        now: f64,
    ) {
        self.observe(cue, now);
        // A relay translates deadlines using its latest offset estimate.
        if !self.latest.is_some_and(|old| {
            old.revision == cue.revision && old.schema == cue.schema && old.value == cue.value
        }) {
            return;
        }
        if let Some(s) = snapshot {
            if s.at >= cue.at
                && s.at <= now + 500.
                && s.data.len() <= 3000
                && self.snapshot.as_ref().is_none_or(|old| old.at < s.at)
            {
                if self.control.as_ref().is_some_and(|c| c.at <= s.at) {
                    self.control = None;
                }
                self.snapshot = Some(s);
            }
        }
    }
    pub(crate) fn take_snapshot(&mut self) -> Option<(ApplicationCue, ApplicationSnapshot)> {
        if !self.consumed {
            return None;
        }
        let cue = self.latest?;
        if let Some(s) = self
            .snapshot
            .as_ref()
            .filter(|s| self.delivered != Some(s.at))
        {
            self.delivered = Some(s.at);
            return Some((cue, s.clone()));
        }
        Some((cue, self.control.take()?))
    }
    pub(crate) fn take_due(&mut self, now: f64) -> Option<ApplicationCue> {
        let cue = self.latest?;
        if self.consumed || now < cue.at {
            return None;
        }
        self.consumed = true;
        Some(cue)
    }
}

#[test]
fn retained_selection_supersedes_pending_and_ignores_replays() {
    let mut state = Selection::default();
    let first = ApplicationCue {
        schema: 1,
        value: 2,
        at: 100.,
        revision: 1,
    };
    let second = ApplicationCue {
        value: 5,
        at: 200.,
        revision: 2,
        ..first
    };
    state.observe(first, 0.);
    state.observe(second, 20.);
    state.observe(first, 30.);
    assert!(state.take_due(100.).is_none());
    assert_eq!(state.take_due(200.), Some(second));
    state.observe(second, 300.);
    assert!(state.take_due(300.).is_none());
}

#[test]
fn snapshots_wait_for_page_and_cannot_regress_or_cross_revisions() {
    let mut state = Selection::default();
    let cue = ApplicationCue {
        schema: 1,
        value: 5,
        at: 100.,
        revision: 2,
    };
    let snap = |at| {
        Some(ApplicationSnapshot {
            at,
            data: "frame".into(),
        })
    };
    state.receive(cue, snap(200.), 220.);
    assert!(state.take_snapshot().is_none());
    assert_eq!(state.take_due(220.), Some(cue));
    state.receive(cue, snap(150.), 230.);
    assert_eq!(state.take_snapshot().unwrap().1.at, 200.);
    state.receive(cue, snap(200.), 240.);
    assert!(state.take_snapshot().is_none());
    state.observe(ApplicationCue { revision: 3, ..cue }, 250.);
    state.receive(cue, snap(260.), 270.);
    state.take_due(270.);
    assert!(state.take_snapshot().is_none());
}

#[test]
fn session_time_needs_probes_but_no_audio() {
    let mut estimate = ClockEstimator::default();
    assert!(estimate.sample(100.).is_none());
    for i in 0..3 {
        let t = i as f64 * 100.;
        estimate.observe(t, t + 55., t + 56., t + 11.);
    }
    let clock = estimate.sample(300.).unwrap();
    assert_eq!(clock.host_ms, 350.);
    assert_eq!(clock.rtt_ms, 10.);
}

/// Rolling clock probes shared by native, browser and external transports.
#[derive(Default)]
pub struct ClockEstimator {
    pub(crate) samples: VecDeque<(f64, f64)>,
}
pub(crate) use ClockEstimator as Estimate;
impl ClockEstimator {
    /// Record local send, host receive, host send and local receive times in ms.
    pub fn observe(&mut self, t0: f64, t1: f64, t2: f64, t3: f64) {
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
    /// Lowest round trip and corresponding host-minus-local offset, in ms.
    pub fn best(&self) -> Option<(f64, f64)> {
        self.samples
            .iter()
            .copied()
            .min_by(|a, b| a.0.total_cmp(&b.0))
    }
    /// Sample synchronized time independently of the playback device.
    pub fn sample(&self, local_ms: f64) -> Option<SessionClock> {
        if !self.ready() {
            return None;
        }
        let (rtt_ms, offset_ms) = self.best()?;
        let host_ms = local_ms + offset_ms;
        host_ms.is_finite().then_some(SessionClock {
            host_ms,
            offset_ms,
            rtt_ms,
        })
    }
    pub fn ready(&self) -> bool {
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

#[test]
fn legacy_hosts_get_only_original_ready_fields() {
    let make = |host: &str| {
        Packet::ready(
            "app1-client".into(),
            host.into(),
            1,
            2.,
            3.,
            Some(4.),
            Some(5),
        )
    };
    let old = serde_json::to_value(make("legacy")).unwrap();
    assert_eq!(
        old,
        serde_json::json!({"type":"ready","node":"app1-client","host":"legacy","group":1,"rtt":2.0,"offset":3.0})
    );
    assert!(matches!(
        serde_json::from_value::<Packet>(old).unwrap(),
        Packet::Ready {
            delivery_ms: None,
            application_ready: None,
            ..
        }
    ));
    assert!(matches!(
        make("app1-host"),
        Packet::Ready {
            delivery_ms: Some(4.),
            application_ready: Some(5),
            ..
        }
    ));
    assert!(follows_views("view1-web"));
    assert!(!participates("view1-web"));
}

#[test]
fn checkpoint_survives_newer_live_updates() {
    let mut selection = Selection::default();
    let cue = ApplicationCue {
        schema: 1,
        value: 1,
        revision: 1,
        at: 0.,
    };
    for (at, live) in [(3., true), (1., false), (4., true)] {
        selection.accept(
            cue,
            Some(ApplicationSnapshot {
                at,
                data: String::new(),
            }),
            5.,
            live,
        );
    }
    assert_eq!(selection.take_due(5.), Some(cue));
    assert_eq!(selection.take_snapshot().unwrap().1.at, 1.);
    assert_eq!(selection.take_snapshot().unwrap().1.at, 4.);
    assert!(selection.take_snapshot().is_none());
}
