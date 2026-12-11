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
        PeerTransport::start(self.session.clone(), self.stop.clone(), self.clock.clone())
    }
}

pub struct PeerTransport {
    clock: Arc<crate::network::Clock>,
    identity: Mutex<Option<(String, String)>>,
    tx: mpsc::SyncSender<String>,
    rx: mpsc::Receiver<String>,
    stop: Arc<AtomicBool>,
}
impl PeerTransport {
    pub(crate) fn start(
        session: Arc<Mutex<Option<zenoh::Session>>>,
        parent: Arc<AtomicBool>,
        clock: Arc<crate::network::Clock>,
    ) -> Self {
        let (tx, input) = mpsc::sync_channel::<String>(32);
        let (output, rx) = mpsc::sync_channel(64);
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
            let (events, messages) = mpsc::sync_channel::<String>(64);
            let Ok(_subscriber) = session
                .declare_subscriber(TOPIC)
                .callback(move |s| {
                    if s.payload().len() <= 4096 {
                        if let Ok(text) = std::str::from_utf8(&s.payload().to_bytes()) {
                            let _ = events.try_send(text.to_owned());
                        }
                    }
                })
                .wait()
            else {
                return;
            };
            let mut identity: Option<(String, String)> = None;
            'connected: while !stopped.load(Ordering::Relaxed) && !parent.load(Ordering::Relaxed) {
                for text in input.try_iter().take(32) {
                    let Ok(packet) = serde_json::from_str::<Packet>(&text) else {
                        break 'connected;
                    };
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
                    if session.put(TOPIC, text.into_bytes()).wait().is_err() {
                        break 'connected;
                    }
                }
                for text in messages.try_iter().take(64) {
                    let Ok(packet) = serde_json::from_str::<Packet>(&text) else {
                        continue;
                    };
                    if host_packet(&packet, identity.as_ref()) && output.try_send(text).is_err() {
                        break 'connected;
                    }
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            if let Some((node, host)) = identity {
                if let Ok(bytes) = serde_json::to_vec(&Packet::Leave { node, host }) {
                    let _ = session.put(TOPIC, bytes).wait();
                }
            }
        });
        Self {
            tx,
            rx,
            stop,
            clock,
            identity: Mutex::new(None),
        }
    }
    /// One complete UTF-8 protocol packet, without BLE framing.
    pub fn send(&self, text: &str) -> anyhow::Result<()> {
        anyhow::ensure!(text.len() <= 4096, "Peer packet exceeds 4096 bytes");
        let packet: Packet = serde_json::from_str(text)?;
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
            .try_send(text.into())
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
        self.send(&serde_json::to_string(&Packet::Ping {
            node,
            host,
            t0: 0.,
        })?)
    }
    /// Nonblocking; adapters must preserve packet order and handle disconnects.
    pub fn try_receive(&self) -> Result<String, mpsc::TryRecvError> {
        self.rx.try_recv()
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
    fn many_peer_channels_keep_clocks_and_requests_isolated_when_one_leaves() {
        let engine = Arc::new(Mutex::new(crate::audio::Engine::default()));
        let mut options = crate::network::Options::host();
        options.advertise = false;
        let host = crate::network::Handle::start(Arc::downgrade(&engine), options);
        let factory = host.peer_host();
        let mut peers: Vec<_> = (0..8)
            .map(|i| (format!("ble-client-{i}"), factory.connect()))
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
            peer.send(&serde_json::json!({"type":"ready","node":node,"host":host_id,"rtt":1.,"offset":0.,"group":1}).to_string()).unwrap();
        }
        let deadline = Instant::now() + Duration::from_secs(3);
        while host.status().ready != 8 {
            assert!(Instant::now() < deadline, "{:?}", host.status());
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(peers.remove(0));
        let deadline = Instant::now() + Duration::from_secs(3);
        while host.status().ready != 7 {
            assert!(
                Instant::now() < deadline,
                "One channel leaving must preserve seven others"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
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
