//! Bounded follower transport for BLE GATT, serial, or other message channels.
//! The channel carries the same clock probes and scheduled control packets as LAN.
use crate::{network::TOPIC, session::Packet};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};
use zenoh::Wait;

/// A reusable host endpoint; each connection receives an isolated peer identity.
#[derive(Clone)]
pub struct PeerHost {
    pub(crate) session: Arc<Mutex<Option<zenoh::Session>>>,
    pub(crate) stop: Arc<AtomicBool>,
    pub(crate) clock: Arc<crate::network::Clock>,
}
impl PeerHost {
    pub fn connect(&self) -> PeerTransport {
        PeerTransport::start(
            self.session.clone(),
            self.stop.clone(),
            self.clock.clone(),
            false,
        )
    }
    /// Adapter answers compact clock probes and only needs discovery before binding.
    pub fn connect_with_local_clock_replies(&self) -> PeerTransport {
        PeerTransport::start(
            self.session.clone(),
            self.stop.clone(),
            self.clock.clone(),
            true,
        )
    }
}

// Never coalesce a checkpoint with a live control. Alternate when a slow
// adapter has both pending so neither stream can starve the other.
#[derive(Default)]
struct PendingApplication {
    revision: u64,
    checkpoint: Option<Packet>,
    control: Option<Packet>,
    prefer_control: bool,
}
impl PendingApplication {
    fn replace(&mut self, revision: u64, live: bool, text: Option<Packet>) {
        if revision < self.revision {
            return;
        }
        if revision != self.revision {
            *self = Self {
                revision,
                ..Self::default()
            };
        }
        if text.is_some() {
            if live {
                self.control = text;
            } else {
                self.checkpoint = text;
            }
        }
    }
    fn take(&mut self) -> Option<Packet> {
        if self.prefer_control && self.control.is_some() || self.checkpoint.is_none() {
            self.prefer_control = false;
            self.control.take()
        } else {
            self.prefer_control = true;
            self.checkpoint.take()
        }
    }
}

pub struct PeerTransport {
    clock: Arc<crate::network::Clock>,
    identity: Mutex<Option<(String, String)>>,
    tx: mpsc::SyncSender<Packet>,
    rx: mpsc::Receiver<Packet>,
    snapshot: Arc<Mutex<PendingApplication>>,
    stop: Arc<AtomicBool>,
}
impl PeerTransport {
    pub(crate) fn start(
        session: Arc<Mutex<Option<zenoh::Session>>>,
        parent: Arc<AtomicBool>,
        clock: Arc<crate::network::Clock>,
        local_clock_replies: bool,
    ) -> Self {
        let (tx, input) = mpsc::sync_channel::<Packet>(32);
        let (output, rx) = mpsc::sync_channel(64);
        let snapshot = Arc::new(Mutex::new(PendingApplication::default()));
        let replaceable = snapshot.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(10);
            let session = loop {
                if stopped.load(Ordering::Relaxed)
                    || parent.load(Ordering::Relaxed)
                    || Instant::now() > deadline
                {
                    return;
                }
                if let Some(session) = session.lock().unwrap().clone() {
                    break session;
                }
                std::thread::sleep(Duration::from_millis(10));
            };
            let (events, messages) = mpsc::sync_channel::<Packet>(64);
            let Ok(_subscriber) = session
                .declare_subscriber(TOPIC)
                .callback(move |s| {
                    if s.payload().len() <= crate::session_codec::MAX_FRAME {
                        if let Ok(packet) = crate::session_codec::decode(&s.payload().to_bytes()) {
                            let _ = events.try_send(packet);
                        }
                    }
                })
                .wait()
            else {
                return;
            };
            let mut identity: Option<(String, String)> = None;
            let mut last_progress = None::<Instant>;
            'connected: while !stopped.load(Ordering::Relaxed) && !parent.load(Ordering::Relaxed) {
                for packet in input.try_iter().take(32) {
                    let Some((node, host)) = follower_identity(&packet) else {
                        break 'connected;
                    };
                    if identity
                        .as_ref()
                        .is_some_and(|id| id != &(node.to_owned(), host.to_owned()))
                    {
                        break 'connected;
                    }
                    identity = Some((node.into(), host.into()));
                    let Ok(bytes) = crate::session_codec::encode(&packet) else {
                        continue;
                    };
                    if session.put(TOPIC, bytes).wait().is_err() {
                        break 'connected;
                    }
                }
                for packet in messages.try_iter().take(64) {
                    if !host_packet(&packet, identity.as_ref()) {
                        continue;
                    }
                    if local_clock_replies {
                        // Filter before the bounded queue. A slow writer can otherwise
                        // disconnect while sending a fragmented application snapshot.
                        match &packet {
                            Packet::Pong { .. } => continue,
                            Packet::Announce { .. } if identity.is_some() => continue,
                            Packet::Progress { .. } => {
                                if last_progress
                                    .is_some_and(|t| t.elapsed() < Duration::from_secs(1))
                                {
                                    continue;
                                }
                                last_progress = Some(Instant::now());
                            }
                            _ => {}
                        }
                    }
                    // A slow GATT link needs only the newest complete state. Never
                    // discard fragments of the packet already in the adapter.
                    if let Packet::Application {
                        cue,
                        live,
                        snapshot,
                        ..
                    } = &packet
                    {
                        let mut slot = replaceable.lock().unwrap();
                        if snapshot.is_some() {
                            slot.replace(cue.revision, *live, Some(packet));
                            continue;
                        }
                        slot.replace(cue.revision, false, None);
                    }
                    if let Err(err) = output.try_send(packet) {
                        log::warn!("Peer output closed: {err}");
                        break 'connected;
                    }
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            if let Some((node, host)) = identity {
                if let Ok(bytes) = crate::session_codec::encode(&Packet::Leave { node, host }) {
                    let _ = session.put(TOPIC, bytes).wait();
                }
            }
        });
        Self {
            tx,
            rx,
            snapshot,
            stop,
            clock,
            identity: Mutex::new(None),
        }
    }
    /// Accept a decoded BLE packet and validate follower identity before forwarding.
    pub fn send_ble(&self, packet: crate::ble_codec::BlePacket) -> anyhow::Result<()> {
        self.send_packet(packet.into())
    }
    pub fn try_receive_ble(&self) -> Result<crate::ble_codec::BlePacket, mpsc::TryRecvError> {
        self.try_receive_packet().map(Into::into)
    }
    pub fn send(&self, text: &str) -> anyhow::Result<()> {
        anyhow::ensure!(text.len() <= 4096, "Peer packet exceeds 4096 bytes");
        self.send_packet(serde_json::from_str(text)?)
    }
    fn send_packet(&self, packet: Packet) -> anyhow::Result<()> {
        anyhow::ensure!(
            follower_identity(&packet).is_some(),
            "Peer cannot publish host clock or controls"
        );
        let (node, host) = follower_identity(&packet).unwrap();
        let mut identity = self.identity.lock().unwrap();
        anyhow::ensure!(
            identity
                .as_ref()
                .is_none_or(|(n, h)| n == node && h == host),
            "Peer identity changed"
        );
        *identity = Some((node.into(), host.into()));
        self.tx
            .try_send(packet)
            .map_err(|e| anyhow::anyhow!("Peer transport unavailable: {e}"))
    }
    /// Timestamp from the exact monotonic clock used for scheduled audio starts.
    pub fn clock_now(&self) -> f64 {
        self.clock.now()
    }
    /// Preserve peer liveness when an adapter uses compact hardware clock probes.
    pub fn clock_heartbeat(&self) -> anyhow::Result<()> {
        let (node, host) = self
            .identity
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| anyhow::anyhow!("Peer identity is not established"))?;
        self.send_packet(Packet::Ping { node, host, t0: 0. })
    }
    /// Expand a compact BLE readiness report using only the bound peer identity.
    pub fn report_ready(
        &self,
        rtt: f64,
        offset: f64,
        group: u8,
        delivery_ms: Option<f64>,
        application_ready: Option<u32>,
    ) -> anyhow::Result<()> {
        let (node, host) = self
            .identity
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| anyhow::anyhow!("Peer identity is not established"))?;
        self.send_packet(Packet::ready(
            node,
            host,
            group,
            rtt,
            offset,
            delivery_ms,
            application_ready,
        ))
    }
    /// Nonblocking; adapters must preserve packet order and handle disconnects.
    pub fn try_receive(&self) -> Result<String, mpsc::TryRecvError> {
        self.try_receive_packet()
            .map(|p| serde_json::to_string(&p).expect("session packet"))
    }
    fn try_receive_packet(&self) -> Result<Packet, mpsc::TryRecvError> {
        match self.rx.try_recv() {
            Err(mpsc::TryRecvError::Empty) => self
                .snapshot
                .lock()
                .unwrap()
                .take()
                .ok_or(mpsc::TryRecvError::Empty),
            result => result,
        }
    }
}
impl Drop for PeerTransport {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}
fn follower_identity(packet: &Packet) -> Option<(&str, &str)> {
    let (node, host) = match packet {
        Packet::Ping { node, host, .. }
        | Packet::Ready { node, host, .. }
        | Packet::Started { node, host, .. }
        | Packet::Request { node, host, .. }
        | Packet::Leave { node, host } => (node, host),
        _ => return None,
    };
    (!node.is_empty() && node.len() <= 128 && !host.is_empty() && host.len() <= 128)
        .then_some((node, host))
}
fn host_packet(packet: &Packet, id: Option<&(String, String)>) -> bool {
    match packet {
        Packet::Announce { host, .. } => id.is_none_or(|(_, h)| h == host),
        Packet::Pong { node, host, .. } | Packet::RequestResult { node, host, .. } => {
            id.is_some_and(|(n, h)| n == node && h == host)
        }
        Packet::Control { target, host, .. } => {
            id.is_some_and(|(n, h)| h == host && target.as_ref().is_none_or(|t| t == n))
        }
        Packet::Application { host, .. } => {
            id.is_some_and(|(node, h)| h == host && crate::session::follows_views(node))
        }
        Packet::Progress { host, .. } => id.is_some_and(|(_, h)| h == host),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn receive_kind(peer: &PeerTransport, kind: &str) -> serde_json::Value {
        let deadline = Instant::now() + Duration::from_secs(6);
        loop {
            if let Ok(text) = peer.try_receive() {
                let packet: serde_json::Value = serde_json::from_str(&text).unwrap();
                if packet["type"] == kind {
                    return packet;
                }
            }
            assert!(Instant::now() < deadline, "Missing {kind}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }
    #[test]
    fn local_clock_adapter_survives_undrained_heartbeats() {
        let engine = Arc::new(Mutex::new(crate::audio::Engine::default()));
        let mut options = crate::network::Options::host();
        options.advertise = false;
        let host = crate::network::Handle::start(Arc::downgrade(&engine), options);
        let peer = host.peer_host().connect_with_local_clock_replies();
        let id = receive_kind(&peer, "announce")["host"].clone();
        peer.send(
            &serde_json::json!({"type":"ping","node":"compact","host":id,"t0":1.}).to_string(),
        )
        .unwrap();
        // Keep the adapter busy for more replies than its outbound capacity.
        for _ in 0..80 {
            peer.clock_heartbeat().unwrap();
            std::thread::sleep(Duration::from_millis(12));
        }
        peer.send(&serde_json::json!({"type":"ready","node":"compact","host":id,"rtt":1.,"offset":0.,"group":1}).to_string()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while host.status().ready == 0 {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        while let Ok(text) = peer.try_receive() {
            assert_ne!(
                serde_json::from_str::<serde_json::Value>(&text).unwrap()["type"],
                "pong"
            );
        }
    }
    #[test]
    fn many_peer_channels_keep_clocks_and_requests_isolated_when_one_leaves() {
        let engine = Arc::new(Mutex::new(crate::audio::Engine::default()));
        let mut options = crate::network::Options::host();
        options.advertise = false;
        let host = crate::network::Handle::start(Arc::downgrade(&engine), options);
        let factory = host.peer_host();
        let mut peers: Vec<_> = (0..8)
            .map(|i| (format!("app1-ble-client-{i}"), factory.connect()))
            .collect();
        let host_id = receive_kind(&peers[0].1, "announce")["host"]
            .as_str()
            .unwrap()
            .to_owned();
        for (index, (node, peer)) in peers.iter().enumerate() {
            peer.send(
                &serde_json::json!({"type":"ping","node":node,"host":host_id,"t0":index})
                    .to_string(),
            )
            .unwrap();
            let pong = receive_kind(peer, "pong");
            assert_eq!(pong["node"], node.as_str());
            assert_eq!(pong["t0"].as_f64(), Some(index as f64));
            peer.send(&serde_json::json!({"type":"ready","node":node,"host":host_id,"rtt":(80.-index as f64*10.),"offset":0.,"group":1}).to_string()).unwrap();
        }
        let deadline = Instant::now() + Duration::from_secs(3);
        while host.status().ready != 8 {
            assert!(Instant::now() < deadline, "{:?}", host.status());
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(host.session_clock().unwrap().rtt_ms, 80.);
        // Peers 1..7 prepared the next transition, but peer 0 hasn't.
        for (_, peer) in &peers[1..] {
            peer.report_ready(70., 0., 1, None, Some(42)).unwrap();
            peer.clock_heartbeat().unwrap();
            receive_kind(peer, "pong");
        }
        assert_eq!(host.status().application_ready, None);
        drop(peers.remove(0));
        let deadline = Instant::now() + Duration::from_secs(3);
        while host.status().ready != 7 {
            assert!(
                Instant::now() < deadline,
                "One channel leaving must preserve seven others"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(host.session_clock().unwrap().rtt_ms, 70.);
        assert_eq!(host.status().application_ready, Some(42));
        let (node, peer) = &peers[0];
        peer.send(&serde_json::json!({"type":"request","node":node,"host":host_id,"request":42,"command":{"action":"play","index": if cfg!(feature = "pd") { 15 } else { 0 }}}).to_string()).unwrap();
        let result = receive_kind(peer, "request_result");
        assert_eq!(result["node"], node.as_str());
        assert_eq!(result["accepted"], true);
        for (node, peer) in &peers[1..] {
            peer.clock_heartbeat().unwrap();
            let pong = receive_kind(peer, "pong");
            assert_eq!(pong["node"], node.as_str());
        }
        assert_eq!(host.status().ready, 7);
    }
    #[test]
    fn external_peer_uses_the_audio_hosts_exact_clock_and_restricts_identity() {
        let engine = Arc::new(Mutex::new(crate::audio::Engine::default()));
        engine
            .lock()
            .unwrap()
            .net_arm(1, Some(0), Instant::now(), None)
            .unwrap();
        let mut options = crate::network::Options::host();
        options.advertise = false;
        let host = crate::network::Handle::start(Arc::downgrade(&engine), options);
        let peer = host.peer_transport();
        let receive = |kind: &str| {
            let timeout = Instant::now() + Duration::from_secs(6);
            loop {
                if let Ok(text) = peer.try_receive() {
                    let packet: serde_json::Value = serde_json::from_str(&text).unwrap();
                    if packet["type"] == kind {
                        return packet;
                    }
                }
                assert!(Instant::now() < timeout, "Missing {kind}");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let announcement = receive("announce");
        let host_id = announcement["host"].as_str().unwrap();
        let before = peer.clock_now();
        peer.send(
            &serde_json::json!({"type":"ping","node":"ble-test","host":host_id,"t0":1234.})
                .to_string(),
        )
        .unwrap();
        let pong = receive("pong");
        let after = peer.clock_now();
        assert_eq!(pong["t0"], 1234.);
        let t1 = pong["t1"].as_f64().unwrap();
        let t2 = pong["t2"].as_f64().unwrap();
        assert!(
            t1 >= before && t2 >= t1 && t2 <= after,
            "Clock probes and playback must share the same epoch and monotonic source"
        );
        assert!(peer
            .send(
                &serde_json::json!({"type":"ping","node":"different-peer","host":host_id,"t0":1.})
                    .to_string()
            )
            .is_err());
        assert!(peer
            .send(
                &serde_json::json!({"type":"announce","host":host_id,"catalog":"injected"})
                    .to_string()
            )
            .is_err());
        assert!(peer.send(&"x".repeat(4097)).is_err());
        peer.clock_heartbeat().unwrap();
        assert_eq!(receive("pong")["t0"], 0.);
        peer.send(&serde_json::json!({"type":"ready","node":"ble-test","host":host_id,"rtt":1.,"offset":0.,"group":1}).to_string()).unwrap();
        let timeout = Instant::now() + Duration::from_secs(3);
        while host.status().ready == 0 {
            assert!(Instant::now() < timeout);
            std::thread::sleep(Duration::from_millis(5));
        }
        peer.send(&serde_json::json!({"type":"request","node":"ble-test","host":host_id,"request":1,"command":{"action":"play","index": if cfg!(feature = "pd") { 15 } else { 0 }}}).to_string()).unwrap();
        let result = receive("request_result");
        assert_eq!(result["accepted"], true, "{result}");
        drop(peer);
        drop(host);
    }
}

#[test]
fn pending_controls_and_checkpoints_get_independent_turns() {
    let sample = |host: &str| Packet::Announce {
        host: host.into(),
        catalog: String::new(),
    };
    let mut p = PendingApplication::default();
    for i in 0..4 {
        p.replace(1, true, Some(sample("control")));
        p.replace(1, false, Some(sample("checkpoint")));
        assert_eq!(
            p.take()
                .map(|packet| match packet {
                    Packet::Announce { host, .. } => host,
                    _ => unreachable!(),
                })
                .as_deref(),
            Some(if i % 2 == 0 { "checkpoint" } else { "control" })
        );
    }
    p.replace(2, false, None);
    p.replace(1, true, Some(sample("stale")));
    assert!(p.take().is_none());
}
