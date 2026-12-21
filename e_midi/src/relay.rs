//! LAN relay for an external clock authority.
use crate::{
    network::{Clock, Options, Status, TOPIC},
    session::{Packet, TransportRequest},
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use zenoh::Wait;
#[derive(Default)]
pub(crate) struct Source(Mutex<State>);
#[derive(Default)]
struct State {
    synced: Option<Instant>,
    control: Option<Packet>,
    progress: Option<Packet>,
    enabled: bool,
    // One report per downstream member. None means still preparing.
    feedback: HashMap<String, (Instant, Option<u32>, Option<f64>)>,
    overflowed: bool,
    events: VecDeque<Packet>,
    requests: VecDeque<(String, u64, TransportRequest)>,
    pending: HashMap<u64, (String, u64, Instant)>,
}
impl Source {
    fn report(&self, node: &str, token: Option<u32>, delivery: Option<f64>) {
        if crate::session::participates(node) {
            self.0.lock().unwrap().feedback.insert(
                node.to_owned(),
                (
                    Instant::now(),
                    token,
                    delivery.filter(|ms| (0.0..=1000.).contains(ms)),
                ),
            );
        }
    }
    pub fn feedback(
        &self,
        mut voting: bool,
        mut token: Option<u32>,
        mut delivery: Option<f64>,
    ) -> (Option<u32>, Option<f64>) {
        let s = self.0.lock().unwrap();
        for (at, ack, ms) in s.feedback.values() {
            // A transport-only bridge forwards downstream consensus.
            if at.elapsed() >= Duration::from_secs(3) || (voting && token != *ack) {
                token = None;
            } else {
                token = *ack;
            }
            voting = true;
            if let Some(ms) = ms {
                delivery = Some(delivery.unwrap_or_default().max(*ms));
            }
        }
        (token, delivery)
    }
    pub fn synced(&self) {
        self.0.lock().unwrap().synced = Some(Instant::now());
    }
    pub fn disconnected(&self) {
        self.0.lock().unwrap().synced = None;
    }
    pub fn observe(&self, packet: &Packet, offset: f64) {
        let mut s = self.0.lock().unwrap();
        let mut p = packet.clone();
        match &mut p {
            Packet::Application { cue, snapshot, .. } => {
                cue.at -= offset;
                if let Some(s) = snapshot {
                    s.at -= offset;
                }
            }
            Packet::Control { at, .. } | Packet::Progress { at, .. } => *at -= offset,
            _ => return,
        }
        match &p {
            Packet::Control {
                target,
                index,
                sequence,
                at,
                ..
            } => {
                if target.is_none() || s.control.is_none() {
                    if index.is_none() {
                        if let Some(mut old) = snapshot(&s, *at) {
                            if let Packet::Control {
                                sequence: n,
                                paused,
                                ..
                            } = &mut old
                            {
                                *n = *sequence;
                                *paused = true;
                            }
                            s.control = Some(old);
                        }
                    } else {
                        s.control = Some(p.clone());
                    }
                    s.progress = None;
                }
                if target.is_some() {
                    return;
                }
            }
            Packet::Application { .. } => {}
            Packet::Progress { at, sequence, .. } => {
                if !matches!(&s.control,Some(Packet::Control{at:start,sequence:current,..}) if sequence==current && at>=start)
                {
                    return;
                }
                s.progress = Some(p.clone());
            }
            _ => return,
        }
        if s.enabled {
            if s.events.len() < 128 {
                s.events.push_back(p);
            } else {
                s.overflowed = true;
                s.synced = None;
                s.events.clear();
            }
        }
    }
    pub fn next_request(&self) -> Option<(String, u64, TransportRequest)> {
        self.0.lock().unwrap().requests.pop_front()
    }
    pub fn sent(&self, seq: u64, node: String, request: u64) {
        self.0
            .lock()
            .unwrap()
            .pending
            .insert(seq, (node, request, Instant::now()));
    }
    pub fn result(&self, seq: u64, accepted: bool, message: String) -> bool {
        let mut s = self.0.lock().unwrap();
        if let Some((node, request, _)) = s.pending.remove(&seq) {
            s.events.push_back(Packet::RequestResult {
                node,
                host: String::new(),
                request,
                accepted,
                message,
            });
            true
        } else {
            false
        }
    }
}
fn snapshot(s: &State, at: f64) -> Option<Packet> {
    let mut p = s.control.clone()?;
    let Packet::Control {
        target,
        position_ms,
        paused,
        at: when,
        index,
        ..
    } = &mut p
    else {
        return None;
    };
    index.as_ref()?;
    let (pos, playing, time) = match &s.progress {
        Some(Packet::Progress {
            position_ms,
            playing,
            at,
            ..
        }) => (*position_ms, *playing, *at),
        _ => (*position_ms, !*paused, *when),
    };
    *position_ms = pos + if playing { (at - time).max(0.) } else { 0. };
    *paused = !playing;
    *when = at;
    *target = None;
    Some(p)
}
fn rehost(p: &mut Packet, id: &str) {
    match p {
        Packet::Control { host, .. }
        | Packet::Application { host, .. }
        | Packet::Progress { host, .. }
        | Packet::RequestResult { host, .. } => *host = id.into(),
        _ => {}
    }
}
pub(crate) fn start(
    source: Arc<Source>,
    clock: Arc<Clock>,
    stop: Arc<AtomicBool>,
    session: Arc<Mutex<Option<zenoh::Session>>>,
    status: Arc<Mutex<Status>>,
    options: Options,
) {
    std::thread::spawn(move || {
        let services_stop = Arc::new(AtomicBool::new(false));
        let result = run(
            &source,
            &clock,
            &stop,
            &session,
            &status,
            options,
            &services_stop,
        );
        services_stop.store(true, Ordering::Relaxed);
        {
            let mut state = source.0.lock().unwrap();
            state.enabled = false;
            state.feedback.clear();
        }
        *session.lock().unwrap() = None;
        let mut s = status.lock().unwrap();
        s.active = false;
        if let Err(e) = result {
            s.message = format!("LAN relay: {e}");
        }
    });
}
fn run(
    source: &Source,
    clock: &Arc<Clock>,
    stop: &Arc<AtomicBool>,
    shared: &Arc<Mutex<Option<zenoh::Session>>>,
    status: &Arc<Mutex<Status>>,
    options: Options,
    services_stop: &Arc<AtomicBool>,
) -> anyhow::Result<()> {
    let mut config = zenoh::Config::default();
    config
        .insert_json5("mode", "\"peer\"")
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    config
        .insert_json5("scouting/multicast/enabled", "false")
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    config
        .insert_json5(
            "listen/endpoints",
            &serde_json::to_string(&vec![format!("tcp/0.0.0.0:{}", options.port)])?,
        )
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let session = zenoh::open(config)
        .wait()
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let port = session
        .info()
        .locators()
        .wait()
        .iter()
        .find_map(|x| {
            x.to_string()
                .split('#')
                .next()?
                .rsplit(':')
                .next()?
                .parse::<u16>()
                .ok()
        })
        .ok_or_else(|| anyhow::anyhow!("No LAN listener"))?;
    let browser = crate::browser_gateway::start(session.clone(), 0, services_stop.clone())?;
    *shared.lock().unwrap() = Some(session.clone());
    {
        let mut s = status.lock().unwrap();
        s.active = true;
        s.relay = true;
        s.native_port = port;
        s.browser_endpoint = browser;
        s.message = "BLE to LAN relay".into();
    }
    if options.advertise {
        crate::network::advertise(port, services_stop.clone(), status.clone());
    }
    let id = format!("app1-ble-relay-{}-{}", std::process::id(), clock.now());
    let (tx, rx) = std::sync::mpsc::sync_channel(256);
    let arrival = clock.clone();
    let _sub = session
        .declare_subscriber(TOPIC)
        .callback(move |sample| {
            if sample.payload().len() > crate::session_codec::MAX_FRAME {
                return;
            }
            if let Ok(p) = crate::session_codec::decode(&sample.payload().to_bytes()) {
                let _ = tx.try_send((p, arrival.now()));
            }
        })
        .wait()
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let mut joining = HashSet::new();
    let mut peers = HashMap::<String, (Instant, bool, u8, u64, Instant)>::new();
    let mut announce = Instant::now() - Duration::from_secs(1);
    {
        let mut state = source.0.lock().unwrap();
        state.enabled = true;
        state.overflowed = false;
        state.events.clear();
    }
    while !stop.load(Ordering::Relaxed) {
        anyhow::ensure!(
            !source.0.lock().unwrap().overflowed,
            "Relay output queue overflow; reconnect LAN clients"
        );
        let ready = source
            .0
            .lock()
            .unwrap()
            .synced
            .is_some_and(|t| t.elapsed() < Duration::from_secs(3));
        if ready && announce.elapsed() >= Duration::from_millis(500) {
            announce = Instant::now();
            crate::network::send(
                &session,
                &Packet::Announce {
                    host: id.clone(),
                    catalog: crate::session::catalog(),
                },
            )?;
        }
        for (packet, received) in rx.try_iter().take(256) {
            match packet {
                Packet::Ping { node, host, t0 }
                    if ready && host == id && t0.is_finite() && node.len() <= 128 =>
                {
                    if !peers.contains_key(&node) && peers.len() >= 64 {
                        continue;
                    }
                    peers
                        .entry(node.clone())
                        .or_insert((
                            Instant::now(),
                            false,
                            1,
                            0,
                            Instant::now() - Duration::from_secs(1),
                        ))
                        .0 = Instant::now();
                    crate::network::send(
                        &session,
                        &Packet::Pong {
                            node,
                            host: id.clone(),
                            t0,
                            t1: received,
                            t2: clock.now(),
                        },
                    )?;
                }
                Packet::Ready {
                    node,
                    host,
                    rtt,
                    delivery_ms,
                    application_ready,
                    offset,
                    group,
                } if ready
                    && host == id
                    && group < 8
                    && rtt.is_finite()
                    && (0. ..=500.).contains(&rtt)
                    && offset.is_finite() =>
                {
                    if let Some(peer) = peers.get_mut(&node) {
                        source.report(&node, application_ready, delivery_ms);
                        let initial = !peer.1;
                        peer.1 = true;
                        peer.2 = group;
                        if initial {
                            joining.insert(node);
                        }
                    }
                }
                Packet::Request {
                    node,
                    host,
                    request,
                    command,
                } if ready && host == id => {
                    if let Some(peer) = peers.get_mut(&node) {
                        if peer.1
                            && request > peer.3
                            && peer.4.elapsed() >= Duration::from_millis(750)
                        {
                            peer.3 = request;
                            peer.4 = Instant::now();
                            let mut s = source.0.lock().unwrap();
                            if s.requests.len() < 16 && s.pending.len() < 64 {
                                s.requests.push_back((node, request, command));
                            } else {
                                drop(s);
                                crate::network::send(
                                    &session,
                                    &Packet::RequestResult {
                                        node,
                                        host: id.clone(),
                                        request,
                                        accepted: false,
                                        message: "Relay busy; retry".into(),
                                    },
                                )?;
                            }
                        }
                    }
                }
                Packet::Leave { node, host } if host == id => {
                    peers.remove(&node);
                    let mut s = source.0.lock().unwrap();
                    s.feedback.remove(&node);
                    s.requests.retain(|r| r.0 != node);
                    s.pending.retain(|_, r| r.0 != node);
                }
                _ => {}
            }
        }
        if ready {
            joining.retain(|node| peers.contains_key(node));
            let s = source.0.lock().unwrap();
            let at = match &s.control {
                Some(Packet::Control { at, .. }) => *at,
                _ => 0.,
            };
            if let Some(p) = snapshot(&s, (clock.now() + 2000.).max(at)) {
                for node in joining.drain() {
                    let mut p = p.clone();
                    if let Packet::Control { target, .. } = &mut p {
                        *target = Some(node);
                    }
                    rehost(&mut p, &id);
                    crate::network::send(&session, &p)?;
                }
            }
        }
        {
            let mut s = source.0.lock().unwrap();
            s.pending
                .retain(|_, r| r.2.elapsed() < Duration::from_secs(10));
            for mut p in s.events.drain(..) {
                if ready {
                    rehost(&mut p, &id);
                    crate::network::send(&session, &p)?;
                }
            }
        }
        peers.retain(|_, p| p.0.elapsed() < Duration::from_secs(5));
        source
            .0
            .lock()
            .unwrap()
            .feedback
            .retain(|node, _| peers.contains_key(node));
        {
            let mut s = status.lock().unwrap();
            s.peers = peers.len();
            s.ready = peers.values().filter(|p| p.1).count();
            s.group_counts = [0; 8];
            for p in peers.values().filter(|p| p.1) {
                s.group_counts[p.2 as usize] += 1;
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn control(sequence: u64, at: f64, index: Option<usize>, target: Option<String>) -> Packet {
        Packet::Control {
            host: "upstream".into(),
            sequence,
            at,
            index,
            target,
            position_ms: 1000.,
            paused: false,
            hash: crate::session::song_hash(0).unwrap(),
            alternating: false,
            performance: None,
        }
    }
    #[test]
    fn snapshot_translates_clock_and_preserves_pause_position() {
        let source = Source::default();
        source.observe(&control(1, 10100., Some(0), None), 10000.);
        let s = source.0.lock().unwrap();
        let p = snapshot(&s, 600.).unwrap();
        drop(s);
        assert!(matches!(
            p,
            Packet::Control {
                at: 600.,
                position_ms: 1500.,
                paused: false,
                ..
            }
        ));
        source.observe(
            &Packet::Progress {
                host: "upstream".into(),
                sequence: 1,
                position_ms: 1800.,
                at: 10900.,
                playing: true,
            },
            10000.,
        );
        source.observe(&control(2, 11100., None, None), 10000.);
        let s = source.0.lock().unwrap();
        assert!(matches!(
            snapshot(&s, 5000.).unwrap(),
            Packet::Control {
                sequence: 2,
                index: Some(0),
                position_ms: 2000.,
                paused: true,
                ..
            }
        ));
    }
    #[test]
    fn ble_to_lan_preserves_upstream_and_relays_multiple_browser_clients() {
        use std::net::TcpStream;
        use tungstenite::{client::IntoClientRequest, Message};
        let root_audio = Arc::new(Mutex::new(crate::audio::Engine::default()));
        let relay_audio = Arc::new(Mutex::new(crate::audio::Engine::default()));
        let lan_audio = Arc::new(Mutex::new(crate::audio::Engine::default()));
        let mut options = Options::host();
        options.advertise = false;
        let root = crate::network::Handle::start(Arc::downgrade(&root_audio), options.clone());
        let peer = root.peer_transport();
        let (relay, wire) = crate::network::Handle::start_external(Arc::downgrade(&relay_audio));
        let bridge_stop = Arc::new(AtomicBool::new(false));
        let stopping = bridge_stop.clone();
        let root_render = root_audio.clone();
        let relay_render = relay_audio.clone();
        let lan_render = lan_audio.clone();
        let bridge = std::thread::spawn(move || {
            while !stopping.load(Ordering::Relaxed) {
                root_render.lock().unwrap().render_at(Instant::now());
                relay_render.lock().unwrap().render_at(Instant::now());
                lan_render.lock().unwrap().render_at(Instant::now());
                while let Ok(text) = peer.try_receive() {
                    if wire.send(&text).is_err() {
                        return;
                    }
                }
                while let Ok(text) = wire.try_receive() {
                    if peer.send(&text).is_err() {
                        return;
                    }
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        let wait = |condition: &dyn Fn() -> bool| {
            let limit = Instant::now() + Duration::from_secs(12);
            while !condition() {
                assert!(Instant::now() < limit, "Timed out: {:?}", relay.status());
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        wait(&|| relay.status().ready > 0);
        relay.request(TransportRequest::Play { index: 0 });
        wait(&|| relay.status().request_message.starts_with("Accepted:"));
        let before = relay.status().sequence;
        assert!(relay.start_relay(options));
        wait(&|| !relay.status().browser_endpoint.is_empty());
        assert!(relay.status().active && !relay.status().host && relay.status().relay);
        assert_eq!(
            relay.status().sequence,
            before,
            "Hosting must not reset upstream playback"
        );
        let lan = crate::network::Handle::start(
            Arc::downgrade(&lan_audio),
            Options::join(Some(format!(
                "tcp/127.0.0.1:{}",
                relay.status().native_port
            ))),
        );
        wait(&|| lan.status().ready > 0);
        lan.status().live.acknowledge(Some(42));
        wait(&|| root.status().application_ready == Some(42));
        relay.status().live.acknowledge(None);
        wait(&|| root.status().application_ready.is_none());
        relay.status().live.acknowledge(Some(42));
        lan.status().live.acknowledge(Some(42));
        wait(&|| root.status().application_ready == Some(42));
        lan.status().live.acknowledge(None);
        wait(&|| root.status().application_ready.is_none());
        wait(&|| lan_audio.lock().unwrap().net_running());
        let root_pos = root_audio.lock().unwrap().net_position().1;
        let lan_pos = lan_audio.lock().unwrap().net_position().1;
        assert!(
            (root_pos - lan_pos).abs() < 35.,
            "LAN late join drift {} ms",
            root_pos - lan_pos
        );
        let connect = || {
            let endpoint = relay.status().browser_endpoint;
            let mut req = endpoint.clone().into_client_request().unwrap();
            req.headers_mut()
                .insert("Origin", "http://127.0.0.1:8766".parse().unwrap());
            let address = endpoint
                .trim_start_matches("ws://")
                .split('/')
                .next()
                .unwrap();
            let stream = TcpStream::connect(address).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(7)))
                .unwrap();
            tungstenite::client(req, stream).unwrap().0
        };
        fn receive(ws: &mut tungstenite::WebSocket<TcpStream>, kind: &str) -> Packet {
            loop {
                if let Message::Binary(text) = ws.read().unwrap() {
                    let p: Packet = crate::session_codec::decode(&text).unwrap();
                    if matches!(
                        (&p, kind),
                        (Packet::Announce { .. }, "announce")
                            | (Packet::Pong { .. }, "pong")
                            | (Packet::Control { .. }, "control")
                            | (Packet::RequestResult { .. }, "request_result")
                    ) {
                        return p;
                    }
                }
            }
        }
        fn send(ws: &mut tungstenite::WebSocket<TcpStream>, p: Packet) {
            ws.send(Message::Binary(
                crate::session_codec::encode(&p).unwrap().into(),
            ))
            .unwrap();
        }
        let mut clients = vec![];
        for number in 0..2 {
            let mut ws = connect();
            let Packet::Announce { host, .. } = receive(&mut ws, "announce") else {
                unreachable!()
            };
            let node = format!("lan-browser-{number}");
            send(
                &mut ws,
                Packet::Ping {
                    node: node.clone(),
                    host: host.clone(),
                    t0: 123.,
                },
            );
            assert!(matches!(
                receive(&mut ws, "pong"),
                Packet::Pong { t0: 123., .. }
            ));
            send(
                &mut ws,
                Packet::Ready {
                    node: node.clone(),
                    host: host.clone(),
                    delivery_ms: None,
                    application_ready: None,
                    rtt: 1.,
                    offset: 0.,
                    group: 1,
                },
            );
            let snapshot = receive(&mut ws, "control");
            assert!(
                matches!(snapshot,Packet::Control{index:Some(0),paused:false,target:Some(_),sequence,..} if sequence==before),
                "before={before}, snapshot={snapshot:?}"
            );
            clients.push((node, host, ws));
        }
        wait(&|| relay.status().peers == 4);
        let (node, host, ws) = &mut clients[0];
        send(
            ws,
            Packet::Request {
                node: node.clone(),
                host: host.clone(),
                request: 42,
                command: TransportRequest::Pause,
            },
        );
        assert!(matches!(
            receive(ws, "request_result"),
            Packet::RequestResult {
                request: 42,
                accepted: true,
                ..
            }
        ));
        assert!(
            matches!(receive(&mut clients[1].2,"control"),Packet::Control{index:None,sequence,..} if sequence>before)
        );
        let _ = clients.remove(0).2.close(None);
        wait(&|| relay.status().peers == 3);
        assert!(
            relay.status().active,
            "A departing LAN guest must not drop BLE"
        );
        // A late guest receives a paused snapshot with the retained song identity.
        let mut late = connect();
        let Packet::Announce { host, .. } = receive(&mut late, "announce") else {
            unreachable!()
        };
        send(
            &mut late,
            Packet::Ping {
                node: "late".into(),
                host: host.clone(),
                t0: 1.,
            },
        );
        receive(&mut late, "pong");
        send(
            &mut late,
            Packet::Ready {
                node: "late".into(),
                host: host.clone(),
                delivery_ms: None,
                application_ready: None,
                rtt: 1.,
                offset: 0.,
                group: 1,
            },
        );
        assert!(matches!(
            receive(&mut late, "control"),
            Packet::Control {
                index: Some(0),
                paused: true,
                ..
            }
        ));
        // Restart from the late guest, including Pd when enabled, then lose BLE.
        std::thread::sleep(Duration::from_millis(800));
        let index = if cfg!(feature = "pd") { 15 } else { 0 };
        send(
            &mut late,
            Packet::Request {
                node: "late".into(),
                host: host.clone(),
                request: 1,
                command: TransportRequest::Play { index },
            },
        );
        assert!(matches!(
            receive(&mut late, "request_result"),
            Packet::RequestResult { accepted: true, .. }
        ));
        wait(&|| lan_audio.lock().unwrap().net_running());
        bridge_stop.store(true, Ordering::Relaxed);
        bridge.join().unwrap();
        wait(&|| !relay.status().active);
        wait(&|| lan.status().ready == 0);
        assert!(
            !lan_audio.lock().unwrap().net_running(),
            "LAN audio must pause after BLE loss"
        );
        // Invalid upstream clocks must not receive fresh relay clock replies.
        send(
            &mut late,
            Packet::Ping {
                node: "late".into(),
                host,
                t0: 999.,
            },
        );
        late.get_mut()
            .set_read_timeout(Some(Duration::from_millis(250)))
            .unwrap();
        loop {
            match late.read() {
                Ok(Message::Binary(t)) => assert!(!matches!(
                    crate::session_codec::decode(&t).unwrap(),
                    Packet::Pong { t0: 999., .. }
                )),
                Ok(_) => {}
                Err(_) => break,
            }
        }
    }
}
