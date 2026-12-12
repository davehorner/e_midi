//! Native follower for message transports such as BLE, without a LAN clock.
use crate::{
    network::{Clock, Command, Status},
    session::{catalog, Estimate, Packet, TransportRequest},
};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex, Weak,
    },
    time::{Duration, Instant},
};

pub struct FollowerTransport {
    incoming: mpsc::SyncSender<(Packet, f64)>,
    outgoing: mpsc::Receiver<String>,
    clock: Arc<Clock>,
    stop: Arc<AtomicBool>,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_follower_measures_host_clock_and_requests_playback() {
        let host_audio = Arc::new(Mutex::new(crate::audio::Engine::default()));
        let follower_audio = Arc::new(Mutex::new(crate::audio::Engine::default()));
        let mut options = crate::network::Options::host();
        options.advertise = false;
        let host = crate::network::Handle::start(Arc::downgrade(&host_audio), options);
        let peer = host.peer_transport();
        let (follower, transport) =
            crate::network::Handle::start_external(Arc::downgrade(&follower_audio));
        assert!(transport.send(&"x".repeat(4097)).is_err());
        assert!(transport
            .send(r#"{"type":"ping","node":"injected","host":"injected","t0":0}"#)
            .is_err());
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut requested = false;
        let mut ready_packets = 0;
        let mut accepted_at = None;
        loop {
            while let Ok(text) = peer.try_receive() {
                transport.send(&text).unwrap();
            }
            while let Ok(text) = transport.try_receive() {
                if serde_json::from_str::<serde_json::Value>(&text).unwrap()["type"] == "ready" {
                    ready_packets += 1;
                }
                peer.send(&text).unwrap();
            }
            let state = follower.status();
            if state.ready > 0 && !requested {
                follower.request(TransportRequest::Play {
                    index: if cfg!(feature = "pd") { 15 } else { 0 },
                });
                requested = true;
            }
            if state.request_message.starts_with("Accepted:") {
                assert!(state.rtt_ms.unwrap().is_finite());
                assert!(state.offset_ms.unwrap().abs() < 250.);
                let accepted = accepted_at.get_or_insert_with(Instant::now);
                if accepted.elapsed() > Duration::from_millis(1100) {
                    break;
                }
            }
            assert!(
                Instant::now() < deadline,
                "Follower did not complete the BLE protocol: {state:?}"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(
            ready_packets, 1,
            "Repeated readiness packets must not congest a low-bandwidth clock link"
        );
        drop(transport);
        let deadline = Instant::now() + Duration::from_secs(1);
        while follower.status().active {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}
impl FollowerTransport {
    pub(crate) fn channels(
        clock: Arc<Clock>,
        stop: Arc<AtomicBool>,
    ) -> (
        Self,
        mpsc::Receiver<(Packet, f64)>,
        mpsc::SyncSender<String>,
    ) {
        let (incoming, rx) = mpsc::sync_channel(128);
        let (tx, outgoing) = mpsc::sync_channel(128);
        (
            Self {
                incoming,
                outgoing,
                clock,
                stop,
            },
            rx,
            tx,
        )
    }
    pub fn clock_now(&self) -> f64 {
        self.clock.now()
    }
    pub fn send(&self, text: &str) -> anyhow::Result<()> {
        let received = self.clock_now();
        anyhow::ensure!(text.len() <= 4096, "BLE session packet exceeds limit");
        let packet: Packet = serde_json::from_str(text)?;
        anyhow::ensure!(
            matches!(
                packet,
                Packet::Announce { .. }
                    | Packet::Pong { .. }
                    | Packet::Control { .. }
                    | Packet::Progress { .. }
                    | Packet::RequestResult { .. }
            ),
            "Follower received a non-host packet"
        );
        self.incoming
            .try_send((packet, received))
            .map_err(|e| anyhow::anyhow!("BLE follower unavailable: {e}"))
    }
    pub fn try_receive(&self) -> Result<String, mpsc::TryRecvError> {
        self.outgoing.try_recv()
    }
}
impl Drop for FollowerTransport {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}
pub(crate) struct Channels {
    pub incoming: mpsc::Receiver<(Packet, f64)>,
    pub outgoing: mpsc::SyncSender<String>,
}
pub(crate) fn run(
    engine: Weak<Mutex<crate::audio::Engine>>,
    commands: mpsc::Receiver<Command>,
    stop: Arc<AtomicBool>,
    status: Arc<Mutex<Status>>,
    clock: Arc<Clock>,
    channels: Channels,
    relay: Arc<crate::relay::Source>,
) {
    let Channels { incoming, outgoing } = channels;
    let send = |packet: Packet| -> anyhow::Result<()> {
        outgoing
            .try_send(serde_json::to_string(&packet)?)
            .map_err(|e| anyhow::anyhow!("BLE output queue: {e}"))
    };
    let id = format!("ble-native-{}-{}", std::process::id(), clock.now());
    let mut host: Option<String> = None;
    let mut estimate = Estimate::default();
    let mut group = 1u8;
    let mut last_ping = Instant::now() - Duration::from_secs(1);
    let mut last_clock = Instant::now();
    let mut last_control = 0;
    let mut request = 0;
    let mut report = Instant::now();
    let mut announced_group = None;
    let result = (|| -> anyhow::Result<()> {
        while !stop.load(Ordering::Relaxed) {
            let Some(audio) = engine.upgrade() else {
                break;
            };
            for (packet, received) in incoming.try_iter().take(128) {
                let observed = packet.clone();
                match packet {
                    Packet::Announce {
                        host: sender,
                        catalog: remote,
                    } => {
                        anyhow::ensure!(
                            remote == catalog(),
                            "BLE song catalog mismatch; update both apps"
                        );
                        if host.is_none() {
                            host = Some(sender);
                            last_clock = Instant::now();
                        }
                    }
                    Packet::Pong {
                        node,
                        host: sender,
                        t0,
                        t1,
                        t2,
                    } if node == id && host.as_ref() == Some(&sender) => {
                        estimate.observe(t0, t1, t2, received);
                        last_clock = Instant::now();
                        if let Some((rtt, offset)) = estimate.best() {
                            let ready = estimate.ready();
                            {
                                let mut s = status.lock().unwrap();
                                s.rtt_ms = Some(rtt);
                                s.offset_ms = Some(offset);
                                s.ready = usize::from(ready);
                                s.peers = 1;
                                s.message = format!(
                                    "BLE · {} · RTT {rtt:.1} ms",
                                    if ready {
                                        "Clock ready"
                                    } else {
                                        "Measuring clock"
                                    }
                                );
                            }
                            if ready {
                                relay.synced();
                            }
                            if ready && announced_group != Some(group) {
                                send(Packet::Ready {
                                    node: id.clone(),
                                    host: sender,
                                    rtt,
                                    offset,
                                    group,
                                })?;
                                announced_group = Some(group);
                            }
                        }
                    }
                    Packet::Control {
                        target,
                        position_ms,
                        paused,
                        host: sender,
                        sequence,
                        at,
                        index,
                        hash,
                        alternating,
                        performance,
                    } if host.as_ref() == Some(&sender)
                        && target.as_ref().is_none_or(|t| t == &id) =>
                    {
                        if sequence < last_control
                            || (sequence == last_control && target.is_none())
                            || !estimate.ready()
                        {
                            continue;
                        }
                        anyhow::ensure!(at.is_finite(), "Invalid BLE playback deadline");
                        if index.is_some_and(|i| {
                            crate::session::song_hash(i).as_deref() != Some(hash.as_str())
                        }) {
                            anyhow::bail!("BLE song content differs from host");
                        }
                        let offset = estimate.best().unwrap().1;
                        let local = at - offset;
                        if !(-250. ..=5000.).contains(&(local - clock.now())) {
                            continue;
                        }
                        {
                            let mut e = audio.lock().unwrap();
                            if target.is_some() {
                                e.net_catch_up(
                                    sequence,
                                    index.ok_or_else(|| {
                                        anyhow::anyhow!("BLE snapshot needs a song")
                                    })?,
                                    clock.deadline(local),
                                    position_ms,
                                    !paused,
                                    performance.clone(),
                                    group as usize,
                                    alternating,
                                )?;
                            } else if performance.is_some() {
                                e.net_arrange(
                                    sequence,
                                    index,
                                    clock.deadline(local),
                                    performance.clone(),
                                    group as usize,
                                )?;
                            } else {
                                e.net_arm(
                                    sequence,
                                    index,
                                    clock.deadline(local),
                                    alternating.then_some(1),
                                )?;
                            }
                        }
                        relay.observe(&observed, offset);
                        last_control = sequence;
                        let mut s = status.lock().unwrap();
                        s.sequence = sequence;
                        s.alternating = alternating;
                        s.group_performance = performance.is_some();
                    }
                    Packet::Progress {
                        host: sender,
                        sequence,
                        position_ms,
                        at,
                        playing,
                    } if host.as_ref() == Some(&sender)
                        && sequence == last_control
                        && estimate.ready() =>
                    {
                        relay.observe(&observed, estimate.best().unwrap().1);
                        let (ours, pos, pending) = {
                            let e = audio.lock().unwrap();
                            let (seq, pos) = e.net_position();
                            (seq, pos, e.net_join_pending())
                        };
                        if ours == sequence && !pending {
                            let age = clock.now() + estimate.best().unwrap().1 - at;
                            if (0. ..=1500.).contains(&age) {
                                let drift = pos - (position_ms + if playing { age } else { 0. });
                                audio
                                    .lock()
                                    .unwrap()
                                    .net_observe_drift(sequence, drift, playing);
                                status.lock().unwrap().drift_ms = Some(drift);
                            }
                        }
                    }
                    Packet::RequestResult {
                        node,
                        host: sender,
                        request: seq,
                        accepted,
                        message,
                    } if node == id && host.as_ref() == Some(&sender) => {
                        if relay.result(seq, accepted, message.clone()) {
                            continue;
                        }
                        if seq != request {
                            continue;
                        }
                        status.lock().unwrap().request_message = format!(
                            "{}: {message}",
                            if accepted {
                                "Accepted"
                            } else {
                                "Host declined"
                            }
                        );
                    }
                    _ => {}
                }
            }
            if estimate.ready() {
                if let Some(host) = &host {
                    if let Some((node, original, command)) = relay.next_request() {
                        request += 1;
                        relay.sent(request, node, original);
                        send(Packet::Request {
                            node: id.clone(),
                            host: host.clone(),
                            request,
                            command,
                        })?;
                    }
                }
            }
            for command in commands.try_iter().take(16) {
                if let Command::Group(value) = command {
                    if value < 8 {
                        group = value;
                        status.lock().unwrap().my_group = group;
                    }
                    continue;
                }
                let command = match command {
                    Command::Request(c) => c,
                    Command::Play(index, false) => TransportRequest::Play { index },
                    Command::Play(index, true) => TransportRequest::TradeBars { index },
                    Command::Pause => TransportRequest::Pause,
                    Command::Perform(_, _) => {
                        status.lock().unwrap().request_message =
                            "Use the host to configure the arrangement".into();
                        continue;
                    }
                    Command::Group(_) => unreachable!(),
                };
                if estimate.ready() {
                    if let Some(host) = &host {
                        request += 1;
                        send(Packet::Request {
                            node: id.clone(),
                            host: host.clone(),
                            request,
                            command,
                        })?;
                        status.lock().unwrap().request_message =
                            "Requested; waiting for BLE host".into();
                    }
                }
            }
            if last_ping.elapsed() >= Duration::from_millis(500) {
                last_ping = Instant::now();
                if let Some(host) = &host {
                    send(Packet::Ping {
                        node: id.clone(),
                        host: host.clone(),
                        t0: clock.now(),
                    })?;
                }
            }
            if last_clock.elapsed() > Duration::from_secs(if host.is_some() { 5 } else { 120 }) {
                anyhow::bail!("BLE clock timed out; playback paused");
            }
            if report.elapsed() >= Duration::from_millis(250) {
                report = Instant::now();
                let (seq, _, started, bar, audible, pending, part) = {
                    let mut e = audio.lock().unwrap();
                    let (seq, pos, started) = e.net_telemetry();
                    let (bar, audible) = e.net_bar_state();
                    (
                        seq,
                        pos,
                        started,
                        bar,
                        audible,
                        e.net_join_pending(),
                        e.net_part(),
                    )
                };
                if let (Some(host), Some((sequence, error_ms))) = (&host, started) {
                    send(Packet::Started {
                        node: id.clone(),
                        host: host.clone(),
                        sequence,
                        error_ms,
                    })?;
                }
                let mut s = status.lock().unwrap();
                s.sequence = seq;
                s.bar = bar;
                s.audible = audible;
                s.catching_up = pending;
                s.part = part;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(())
    })();
    relay.disconnected();
    if let Some(host) = host {
        let _ = send(Packet::Leave { node: id, host });
    }
    if let Some(audio) = engine.upgrade() {
        audio.lock().unwrap().net_disconnect_follower();
    }
    let mut s = status.lock().unwrap();
    s.active = false;
    s.ready = 0;
    s.message = result
        .err()
        .map_or_else(|| "BLE clock disconnected".into(), |e| e.to_string());
}
