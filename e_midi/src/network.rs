//! Opt-in LAN music sessions: Zenoh transport, clock estimates and scheduled PCM.
#[cfg(test)]
use crate::session::hash;
use crate::session::{catalog, Estimate, Packet, TransportRequest};
use crate::{audio::Engine, portable::embedded_songs};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex, Weak,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use zenoh::Wait;

pub const DEFAULT_PORT: u16 = 7447;
pub const SERVICE_TYPE: &str = "_e-midi._tcp";
pub(crate) const TOPIC: &str = "emidi/sync/v1/visible-dave";
const LEAD_MS: f64 = 2000.;
#[derive(Clone, Debug)]
pub struct Options {
    pub host: bool,
    pub endpoint: Option<String>,
    pub port: u16,
    pub advertise: bool,
}
impl Options {
    pub fn host() -> Self {
        Self {
            host: true,
            endpoint: None,
            port: 0,
            advertise: true,
        }
    }
    pub fn join(endpoint: Option<String>) -> Self {
        Self {
            host: false,
            endpoint,
            port: DEFAULT_PORT,
            advertise: false,
        }
    }
}
mod live_controls;
pub use live_controls::LiveControls;
#[derive(Clone, Default, Debug, Serialize, Deserialize)]
pub struct Status {
    #[serde(skip)]
    pub(crate) selection: crate::session::Selection,
    #[serde(skip)]
    pub live: LiveControls,
    #[serde(default)]
    pub control_delivery_ms: Option<f64>,
    /// Common transition acknowledged by all currently ready peers.
    #[serde(default)]
    pub application_ready: Option<u32>,
    #[serde(default)]
    pub relay: bool,
    #[serde(default)]
    pub connection_events: u64,
    #[serde(default)]
    pub remote_endpoint: String,
    #[serde(default)]
    pub native_port: u16,
    pub catching_up: bool,
    pub request_message: String,
    pub audible: bool,
    pub playback_group: Option<u8>,
    pub part: String,
    pub active: bool,
    pub host: bool,
    pub peers: usize,
    pub ready: usize,
    pub message: String,
    pub offset_ms: Option<f64>,
    pub rtt_ms: Option<f64>,
    pub start_error_ms: Option<f64>,
    pub drift_ms: Option<f64>,
    pub sequence: u64,
    pub discovery: String,
    pub peer_start_error_ms: Option<f64>,
    pub alternating: bool,
    pub bar: usize,
    pub turn: String,
    pub my_group: u8,
    pub group_counts: [usize; 8],
    pub group_performance: bool,
    #[serde(skip)]
    pub browser_endpoint: String,
}
pub(crate) enum Command {
    Request(TransportRequest),
    Play(usize, bool),
    Pause,
    Perform(usize, crate::arrangement::Arrangement),
    Group(u8),
}
pub(crate) struct Handle {
    external: Option<Arc<crate::relay::Source>>,
    relay_status: Arc<Mutex<Status>>,
    clock: Arc<Clock>,
    peer_session: Arc<Mutex<Option<zenoh::Session>>>,
    stop: Arc<AtomicBool>,
    status: Arc<Mutex<Status>>,
    tx: mpsc::SyncSender<Command>,
    engine: Weak<Mutex<Engine>>,
}
impl Drop for Handle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(engine) = self.engine.upgrade() {
            engine.lock().unwrap().net_cancel();
        }
    }
}
impl Handle {
    pub(crate) fn start_external(
        engine: Weak<Mutex<Engine>>,
    ) -> (Self, crate::follower_transport::FollowerTransport) {
        let clock = Arc::new(Clock::new());
        let stop = Arc::new(AtomicBool::new(false));
        let status = Arc::new(Mutex::new(Status {
            active: true,
            my_group: 1,
            message: "Connecting BLE clock".into(),
            ..Default::default()
        }));
        let (tx, rx) = mpsc::sync_channel(16);
        let (transport, incoming, outgoing) =
            crate::follower_transport::FollowerTransport::channels(clock.clone(), stop.clone());
        let external = Arc::new(crate::relay::Source::default());
        let relay = external.clone();
        let handle = Self {
            external: Some(external),
            relay_status: Arc::new(Mutex::new(Status::default())),
            clock: clock.clone(),
            peer_session: Arc::new(Mutex::new(None)),
            stop: stop.clone(),
            status: status.clone(),
            tx,
            engine: engine.clone(),
        };
        std::thread::spawn(move || {
            crate::follower_transport::run(
                engine,
                rx,
                stop,
                status,
                clock,
                crate::follower_transport::Channels { incoming, outgoing },
                relay,
            )
        });
        (handle, transport)
    }
    pub(crate) fn request(&self, command: TransportRequest) {
        let _ = self.tx.try_send(Command::Request(command));
    }
    pub(crate) fn start(engine: Weak<Mutex<Engine>>, options: Options) -> Self {
        let clock = Arc::new(Clock::new());
        let shared_clock = clock.clone();
        let peer_session = Arc::new(Mutex::new(None));
        let session_ready = peer_session.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let sequence = if options.host {
            engine
                .upgrade()
                .map_or(0, |engine| engine.lock().unwrap().net_adopt_host())
        } else {
            0
        };
        let status = Arc::new(Mutex::new(Status {
            active: true,
            host: options.host,
            message: "Starting network session".into(),
            my_group: if options.host { 0 } else { 1 },
            sequence,
            ..Default::default()
        }));
        let (tx, rx) = mpsc::sync_channel(16);
        let shared = status.clone();
        let stopping = stop.clone();
        let audio = engine.clone();
        std::thread::spawn(move || {
            if let Err(e) = run(
                audio,
                options,
                rx,
                &stopping,
                &shared,
                &session_ready,
                &shared_clock,
            ) {
                let mut s = shared.lock().unwrap();
                s.message = format!("Network: {e}");
                s.active = false;
            }
        });
        Self {
            external: None,
            relay_status: Arc::new(Mutex::new(Status::default())),
            clock,
            peer_session,
            stop,
            status,
            tx,
            engine,
        }
    }
    pub(crate) fn session_clock(&self) -> Option<crate::session::SessionClock> {
        let s = self.status.lock().unwrap();
        if !s.active || (!s.host && s.ready == 0) {
            return None;
        }
        let offset_ms = if s.host { 0. } else { s.offset_ms? };
        if !offset_ms.is_finite() {
            return None;
        }
        Some(crate::session::SessionClock {
            host_ms: self.clock.now() + offset_ms,
            offset_ms,
            rtt_ms: s.rtt_ms.unwrap_or_default(),
        })
    }
    pub(crate) fn session_deadline(&self, host_ms: f64) -> Option<Instant> {
        let local = host_ms - self.session_clock()?.offset_ms;
        (0. ..=5000.)
            .contains(&(local - self.clock.now()))
            .then(|| self.clock.deadline(local))
    }
    pub(crate) fn publish(
        &self,
        schema: u32,
        value: u32,
        lead_ms: u32,
    ) -> anyhow::Result<crate::session::ApplicationCue> {
        let mut s = self.status.lock().unwrap();
        anyhow::ensure!(s.active && s.host, "Only a session host can publish");
        anyhow::ensure!(lead_ms <= 5000, "Lead time exceeds five seconds");
        let now = self.clock.now();
        let cue = crate::session::ApplicationCue {
            schema,
            value,
            at: now.floor() + f64::from(lead_ms),
            revision: s.selection.latest.map_or(1, |c| c.revision + 1),
        };
        s.selection.observe(cue, now);
        Ok(cue)
    }
    pub(crate) fn current_application(&self) -> Option<crate::session::ApplicationCue> {
        self.status.lock().unwrap().selection.latest
    }
    pub(crate) fn snapshot(&self, revision: u64, data: String) -> bool {
        if data.len() > 3000
            || !data
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"+/=_-".contains(&b))
        {
            return false;
        }
        let mut s = self.status.lock().unwrap();
        if !s.host || !s.active {
            return false;
        }
        let Some(cue) = s.selection.latest else {
            return false;
        };
        if cue.revision != revision {
            return false;
        }
        let at = self.clock.now();
        if at < cue.at {
            return false;
        }
        s.selection.snapshot = Some(crate::session::ApplicationSnapshot { at, data });
        true
    }
    pub(crate) fn take_snapshot(
        &self,
    ) -> Option<(
        crate::session::ApplicationCue,
        crate::session::ApplicationSnapshot,
    )> {
        let mut s = self.status.lock().unwrap();
        if s.host || !s.active || s.ready == 0 {
            return None;
        }
        s.selection.take_snapshot()
    }
    pub(crate) fn take_due(&self) -> Option<crate::session::ApplicationCue> {
        let now = self.session_clock()?.host_ms;
        self.status.lock().unwrap().selection.take_due(now)
    }
    pub(crate) fn status(&self) -> Status {
        let mut s = self.status.lock().unwrap().clone();
        let relay = self.relay_status.lock().unwrap();
        if relay.relay {
            s.relay = true;
            s.native_port = relay.native_port;
            s.browser_endpoint = relay.browser_endpoint.clone();
            s.peers += relay.peers;
            s.ready += relay.ready;
            s.connection_events += relay.connection_events;
            for (count, guests) in s.group_counts.iter_mut().zip(relay.group_counts) {
                *count += guests;
            }
            s.message = format!(
                "{} - {} LAN peers{}",
                s.message,
                relay.peers,
                if relay.active {
                    String::new()
                } else {
                    format!(" ({})", relay.message)
                }
            );
        }
        s
    }
    pub(crate) fn start_relay(&self, options: Options) -> bool {
        let Some(source) = &self.external else {
            return false;
        };
        let mut status = self.relay_status.lock().unwrap();
        if !status.active {
            status.active = true;
            status.relay = true;
            crate::relay::start(
                source.clone(),
                self.clock.clone(),
                self.stop.clone(),
                self.peer_session.clone(),
                self.relay_status.clone(),
                options,
            );
        }
        true
    }
    pub(crate) fn peer_transport(&self) -> crate::peer_transport::PeerTransport {
        self.peer_host().connect()
    }
    pub(crate) fn peer_host(&self) -> crate::peer_transport::PeerHost {
        crate::peer_transport::PeerHost {
            session: self.peer_session.clone(),
            stop: self.stop.clone(),
            clock: self.clock.clone(),
        }
    }
    pub(crate) fn play(&self, index: usize) {
        let _ = self.tx.try_send(Command::Play(index, false));
    }
    pub(crate) fn assign_index(&self, index: usize) {
        if self.status().host {
            self.play(index);
        } else {
            self.request(TransportRequest::Play { index });
        }
    }
    pub(crate) fn trade_bars(&self, index: usize) {
        let _ = self.tx.try_send(Command::Play(index, true));
    }
    pub(crate) fn pause(&self) {
        let _ = self.tx.try_send(Command::Pause);
    }
    pub(crate) fn set_group(&self, group: u8) {
        let _ = self.tx.try_send(Command::Group(group));
    }
    pub(crate) fn perform(&self, index: usize, plan: crate::arrangement::Arrangement) {
        let _ = self.tx.try_send(Command::Perform(index, plan));
    }
}

pub(crate) struct Clock {
    epoch: f64,
    start: Instant,
}
impl Clock {
    fn new() -> Self {
        Self {
            epoch: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs_f64()
                * 1000.,
            start: Instant::now(),
        }
    }
    pub(crate) fn now(&self) -> f64 {
        self.epoch + self.start.elapsed().as_secs_f64() * 1000.
    }
    pub(crate) fn deadline(&self, local_ms: f64) -> Instant {
        self.start + Duration::from_secs_f64(((local_ms - self.epoch) / 1000.).max(0.))
    }
}
pub(crate) fn send(session: &zenoh::Session, packet: &Packet) -> anyhow::Result<()> {
    let bytes = serde_json::to_vec(packet)?;
    session
        .put(TOPIC, bytes)
        .wait()
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok(())
}

fn run(
    engine: Weak<Mutex<Engine>>,
    options: Options,
    commands: mpsc::Receiver<Command>,
    stop: &Arc<AtomicBool>,
    status: &Arc<Mutex<Status>>,
    peer_session: &Arc<Mutex<Option<zenoh::Session>>>,
    clock: &Arc<Clock>,
) -> anyhow::Result<()> {
    let id = format!(
        "app1-{:x}-{}",
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos(),
        std::process::id()
    );
    let catalog = catalog();
    let mut config = zenoh::Config::default();
    config
        .insert_json5("mode", "\"peer\"")
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    config
        .insert_json5("scouting/multicast/enabled", "false")
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let endpoint = if options.host {
        None
    } else if let Some(endpoint) = options.endpoint.clone() {
        Some(endpoint)
    } else {
        status.lock().unwrap().message = "Discovering _e-midi._tcp with Zeroconf".into();
        Some(discover(stop)?)
    };
    if let Some(endpoint) = &endpoint {
        status.lock().unwrap().remote_endpoint = endpoint.clone();
    }
    if options.host {
        config
            .insert_json5(
                "listen/endpoints",
                &format!("[\"tcp/0.0.0.0:{}\"]", options.port),
            )
            .map_err(|e| anyhow::anyhow!("{e}"))?;
    } else {
        config
            .insert_json5("listen/endpoints", "[]")
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        config
            .insert_json5(
                "connect/endpoints",
                &serde_json::to_string(&vec![endpoint.as_ref().unwrap()])?,
            )
            .map_err(|e| anyhow::anyhow!("{e}"))?;
    }
    let session = zenoh::open(config)
        .wait()
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    *peer_session.lock().unwrap() = Some(session.clone());
    let port = if options.host {
        session
            .info()
            .locators()
            .wait()
            .iter()
            .find_map(|locator| {
                let text = locator.to_string();
                text.strip_prefix("tcp/")?
                    .split('#')
                    .next()?
                    .rsplit(':')
                    .next()?
                    .parse::<u16>()
                    .ok()
                    .filter(|p| *p > 0)
            })
            .ok_or_else(|| anyhow::anyhow!("Music host has no listening TCP port"))?
    } else {
        options.port
    };
    if options.host {
        status.lock().unwrap().native_port = port;
    }
    log::info!(
        "e_midi connected role={} endpoint={:?}",
        if options.host { "host" } else { "follower" },
        endpoint
    );
    match crate::browser_gateway::start(
        session.clone(),
        if options.host && options.port != 0 {
            port.saturating_add(1)
        } else {
            0
        },
        stop.clone(),
    ) {
        Ok(endpoint) => {
            // Opt-in local automation: keep pairing credentials out of telemetry,
            // while allowing a test runner to connect without clipboard steps.
            if let Some(path) = std::env::var_os("EMIDI_BROWSER_ENDPOINT_FILE") {
                if let Err(error) = std::fs::write(path, &endpoint) {
                    log::warn!("Could not write requested browser endpoint file: {error}");
                }
            }
            status.lock().unwrap().browser_endpoint = endpoint;
        }
        Err(e) => log::warn!("e_midi browser gateway: {e}"),
    }
    let (tx, rx) = mpsc::sync_channel(256);
    let _sub = session
        .declare_subscriber(TOPIC)
        .callback(move |s| {
            if s.payload().len() > 4096 {
                return;
            }
            let payload = s.payload().to_bytes();
            if payload.len() <= 4096 {
                if let Ok(p) = serde_json::from_slice::<Packet>(&payload) {
                    let _ = tx.try_send(p);
                }
            }
        })
        .wait()
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    if options.host && options.advertise {
        advertise(port, stop.clone(), status.clone());
    }
    status.lock().unwrap().message = if options.host {
        format!("Host :{} · waiting for phone", port)
    } else {
        format!("Connecting to {}", endpoint.unwrap())
    };
    log::info!(
        "e_midi network role={} id={} port={}",
        if options.host { "host" } else { "follower" },
        id,
        port
    );
    let mut host_id = if options.host { Some(id.clone()) } else { None };
    let mut host_seen = Instant::now();
    let mut estimate = Estimate::default();
    let mut peers: HashMap<String, (Instant, bool, u8)> = HashMap::new();
    let mut group = if options.host { 0u8 } else { 1u8 };
    let mut performance: Option<crate::arrangement::Arrangement> = None;
    let mut sequence = status.lock().unwrap().sequence;
    let mut last_control = 0;
    // Keep one current RTT per ready peer. The last reporter may be the
    // fastest participant in a mixed LAN / BLE session.
    let mut peer_rtt = HashMap::<String, f64>::new();
    let mut peer_delivery = HashMap::<String, f64>::new();
    let mut acknowledgements = HashMap::<String, (u32, Instant)>::new();
    let mut sent_snapshot = None;
    let mut sent_revision = 0;
    let mut last_selection = Instant::now();
    let mut last_application_ack = None;
    let mut last_tick = Instant::now() - Duration::from_secs(2);
    let mut last_report = Instant::now();
    let mut last_bar = None;
    let mut inputs = HashMap::<String, u64>::new();
    let mut requests: HashMap<String, (u64, Instant)> = HashMap::new();
    let mut next_request = 0u64;
    let mut joining: HashSet<String> = HashSet::new();
    while !stop.load(Ordering::Relaxed) {
        let Some(audio) = engine.upgrade() else {
            break;
        };
        let mut remote_commands = Vec::new();
        inputs.retain(|node, _| peers.contains_key(node));
        requests.retain(|node, _| peers.contains_key(node));
        for packet in rx.try_iter().take(256) {
            let received = clock.now();
            match packet {
                Packet::Application {
                    host,
                    cue,
                    live,
                    snapshot,
                } if !options.host && host_id.as_ref() == Some(&host) && estimate.ready() => {
                    let mut s = status.lock().unwrap();
                    let now = clock.now() + estimate.best().unwrap().1;
                    let handled = s
                        .live
                        .receive(s.selection.latest, cue, snapshot.as_ref(), now);
                    if !handled {
                        s.selection.accept(cue, snapshot, now, live);
                    }
                }
                Packet::RequestResult {
                    node,
                    host,
                    request,
                    accepted,
                    message,
                } if !options.host
                    && node == id
                    && host_id.as_ref() == Some(&host)
                    && request == next_request =>
                {
                    status.lock().unwrap().request_message = format!(
                        "{}: {message}",
                        if accepted {
                            "Accepted"
                        } else {
                            "Host declined"
                        }
                    );
                }
                Packet::Request {
                    node,
                    host,
                    request,
                    command,
                } if options.host && host == id => {
                    let reply = |accepted, message: String| {
                        send(
                            &session,
                            &Packet::RequestResult {
                                node: node.clone(),
                                host: id.clone(),
                                request,
                                accepted,
                                message,
                            },
                        )
                    };
                    if !peers.get(&node).is_some_and(|(seen, ready, _)| {
                        *ready && seen.elapsed() < Duration::from_secs(5)
                    }) {
                        reply(
                            false,
                            "Join and synchronize before requesting transport".into(),
                        )?;
                        continue;
                    }
                    if let TransportRequest::Application { data } = command {
                        let previous = inputs.entry(node.clone()).or_default();
                        if request > *previous {
                            *previous = request;
                            status.lock().unwrap().live.input(node, data);
                        }
                        continue;
                    }
                    if requests.get(&node).is_some_and(|(last, at)| {
                        request <= *last || at.elapsed() < Duration::from_millis(750)
                    }) {
                        reply(
                            false,
                            "Request already handled or too soon; wait a moment".into(),
                        )?;
                        continue;
                    }
                    requests.insert(node.clone(), (request, Instant::now()));
                    let command = match command {
                        TransportRequest::Play { index } => Ok(Command::Play(index, false)),
                        TransportRequest::TradeBars { index } => Ok(Command::Play(index, true)),
                        TransportRequest::Application { .. } => unreachable!(),
                        TransportRequest::Pause => Ok(Command::Pause),
                        TransportRequest::Perform { index, parts, bars } => embedded_songs()
                            .get(index)
                            .ok_or_else(|| anyhow::anyhow!("Unknown song"))
                            .and_then(|song| crate::portable::parse_midi(song.bytes))
                            .and_then(|score| {
                                crate::arrangement::Arrangement::call_response(&score, parts, bars)
                            })
                            .map(|plan| Command::Perform(index, plan)),
                    };
                    match command {
                        Ok(command) if remote_commands.len() < 16 => {
                            remote_commands.push((command, Some((node, request))))
                        }
                        Ok(_) => reply(false, "Host request queue is full".into())?,
                        Err(e) => reply(false, e.to_string())?,
                    }
                }
                Packet::Leave { node, host } if options.host && host == id => {
                    peers.remove(&node);
                    peer_rtt.remove(&node);
                    peer_delivery.remove(&node);
                    acknowledgements.remove(&node);
                }
                Packet::Announce {
                    host,
                    catalog: remote,
                } if !options.host => {
                    if remote != catalog {
                        status.lock().unwrap().message =
                            "Catalog mismatch; cannot synchronize".into();
                        continue;
                    }
                    if host_id.is_none() {
                        host_id = Some(host);
                        host_seen = Instant::now();
                    }
                }
                Packet::Ping { node, host, t0 } if options.host && host == id => {
                    if peers.len() >= 64 && !peers.contains_key(&node) {
                        continue;
                    }
                    peers
                        .entry(node.clone())
                        .or_insert((Instant::now(), false, 1))
                        .0 = Instant::now();
                    send(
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
                Packet::Pong {
                    node,
                    host,
                    t0,
                    t1,
                    t2,
                } if !options.host && node == id && host_id.as_ref() == Some(&host) => {
                    host_seen = Instant::now();
                    estimate.observe(t0, t1, t2, received);
                    if let Some((rtt, offset)) = estimate.best() {
                        let mut s = status.lock().unwrap();
                        s.rtt_ms = Some(rtt);
                        s.offset_ms = Some(offset);
                        s.ready = usize::from(estimate.ready());
                        s.peers = 1;
                        s.message = format!(
                            "{} · RTT {:.1} ms · clock {:+.1} ms",
                            if estimate.ready() {
                                if last_control == 0 {
                                    "Clock ready; waiting for shared start"
                                } else {
                                    "Clock ready; shared transport received"
                                }
                            } else {
                                "Measuring clock"
                            },
                            rtt,
                            offset
                        );
                        drop(s);
                        // Refresh on a clock reply even if a previous datagram was lost.
                        if estimate.ready() {
                            let live = status.lock().unwrap().live.clone();
                            last_application_ack = live.acknowledged();
                            send(
                                &session,
                                &Packet::ready(
                                    id.clone(),
                                    host,
                                    group,
                                    rtt,
                                    offset,
                                    live.delivery_ms(),
                                    last_application_ack,
                                ),
                            )?;
                        }
                    }
                }
                Packet::Ready {
                    node,
                    host,
                    rtt,
                    delivery_ms,
                    application_ready,
                    offset,
                    group,
                } if options.host
                    && host == id
                    && (0.0..=500.0).contains(&rtt)
                    && offset.is_finite()
                    && group < 8 =>
                {
                    if peers.len() >= 64 && !peers.contains_key(&node) {
                        continue;
                    }
                    let newly_ready = !peers.get(&node).is_some_and(|(_, ready, _)| *ready);
                    if newly_ready {
                        joining.insert(node.clone());
                    }
                    if let Some(ms) = delivery_ms.filter(|ms| (0.0..=1000.).contains(ms)) {
                        peer_delivery.insert(node.clone(), ms);
                    } else {
                        peer_delivery.remove(&node);
                    }
                    peer_rtt.insert(node.clone(), rtt);
                    if let Some(token) = application_ready {
                        acknowledgements.insert(node.clone(), (token, Instant::now()));
                    } else {
                        acknowledgements.remove(&node);
                    }
                    peers.insert(node, (Instant::now(), true, group));
                    let mut s = status.lock().unwrap();
                    if newly_ready {
                        s.connection_events += 1;
                    }
                    s.offset_ms = Some(offset);
                }
                Packet::Control {
                    target,
                    position_ms,
                    paused,
                    host,
                    sequence: seq,
                    at,
                    index,
                    hash: remote,
                    alternating,
                    performance: plan,
                } if !options.host
                    && host_id.as_ref() == Some(&host)
                    && target.as_ref().is_none_or(|node| node == &id)
                    && (seq > last_control || (target.is_some() && seq == last_control)) =>
                {
                    if !estimate.ready() || !at.is_finite() {
                        continue;
                    }
                    let (_, offset) = estimate.best().unwrap();
                    let local = at - offset;
                    if !(-250. ..=5000.).contains(&(local - clock.now())) {
                        continue;
                    }
                    if let Some(i) = index {
                        if crate::session::song_hash(i).as_deref() != Some(remote.as_str()) {
                            continue;
                        }
                    }
                    let armed = {
                        let mut e = audio.lock().unwrap();
                        if stop.load(Ordering::Relaxed) {
                            break;
                        }
                        if target.is_some() {
                            match index {
                                Some(index) => e.net_catch_up(
                                    seq,
                                    index,
                                    clock.deadline(local),
                                    position_ms,
                                    !paused,
                                    plan.clone(),
                                    group as usize,
                                    alternating,
                                ),
                                None => Err(anyhow::anyhow!("Join snapshot needs a song")),
                            }
                        } else if let Some(p) = plan.clone() {
                            e.net_arrange(
                                seq,
                                index,
                                clock.deadline(local),
                                Some(p),
                                group as usize,
                            )
                        } else {
                            e.net_arm(seq, index, clock.deadline(local), alternating.then_some(1))
                        }
                    };
                    if let Err(err) = armed {
                        status.lock().unwrap().message = format!("Transport rejected: {err}");
                        continue;
                    }
                    last_control = seq;
                    {
                        let mut s = status.lock().unwrap();
                        s.sequence = seq;
                        s.alternating = alternating;
                        s.group_performance = plan.is_some();
                    }
                    performance = plan;
                    log::info!(
                        "e_midi scheduled seq={} role=follower index={:?} lead_ms={:.1}",
                        seq,
                        index,
                        local - clock.now()
                    );
                }
                Packet::Started {
                    node,
                    host,
                    sequence: seq,
                    error_ms,
                } if options.host && host == id && error_ms.is_finite() => {
                    log::info!(
                        "e_midi peer started node={} seq={} scheduler_error_ms={:.3}",
                        node,
                        seq,
                        error_ms
                    );
                    status.lock().unwrap().peer_start_error_ms = Some(error_ms);
                }
                Packet::Progress {
                    host,
                    sequence: seq,
                    position_ms,
                    at,
                    playing,
                } if !options.host
                    && host_id.as_ref() == Some(&host)
                    && estimate.ready()
                    && position_ms.is_finite()
                    && at.is_finite() =>
                {
                    let ((ours, pos), pending) = {
                        let e = audio.lock().unwrap();
                        (e.net_position(), e.net_join_pending())
                    };
                    if ours == seq && seq > 0 && !pending {
                        let offset = estimate.best().unwrap().1;
                        let age = clock.now() + offset - at;
                        let drift = pos - (position_ms + if playing { age } else { 0. });
                        status.lock().unwrap().drift_ms = Some(drift);
                        if (0. ..=1500.).contains(&age) {
                            audio.lock().unwrap().net_observe_drift(seq, drift, playing);
                        }
                    }
                }
                _ => {}
            }
        }
        peers.retain(|_, (seen, _, _)| seen.elapsed() < Duration::from_secs(5));
        if !options.host && host_id.is_some() && host_seen.elapsed() > Duration::from_secs(5) {
            audio.lock().unwrap().net_disconnect_follower();
            host_id = None;
            estimate = Estimate::default();
            last_control = 0;
            let mut s = status.lock().unwrap();
            s.selection = Default::default();
            s.ready = 0;
            s.peers = 0;
            s.message = "Host disconnected; waiting for clock exchange".into();
        }
        if options.host {
            let mut s = status.lock().unwrap();
            peer_rtt.retain(|node, _| peers.contains_key(node));
            acknowledgements.retain(|node, (_, at)| {
                peers.contains_key(node) && at.elapsed() < Duration::from_secs(3)
            });
            let mut ready_nodes = peers
                .iter()
                .filter(|(node, (_, ready, _))| *ready && crate::session::participates(node))
                .map(|(node, _)| acknowledgements.get(node).map(|(id, _)| *id));
            s.application_ready = ready_nodes
                .next()
                .flatten()
                .filter(|id| ready_nodes.all(|v| v == Some(*id)));
            peer_delivery.retain(|node, _| peers.contains_key(node));
            s.control_delivery_ms = peer_delivery.values().copied().reduce(f64::max);
            s.rtt_ms = peer_rtt.values().copied().reduce(f64::max);
            s.peers = peers.len();
            s.ready = peers.values().filter(|(_, r, _)| *r).count();
            s.group_counts = [0; 8];
            s.group_counts[group as usize] = 1;
            for (_, ready, g) in peers.values() {
                if *ready {
                    s.group_counts[*g as usize] += 1;
                }
            }
            s.message = format!("Host :{} · {} peer(s), {} ready", port, s.peers, s.ready);
        }
        for (command, requester) in commands
            .try_iter()
            .take(16)
            .map(|c| (c, None))
            .chain(remote_commands)
        {
            if let Command::Request(command) = command {
                if !options.host && estimate.ready() {
                    if let Some(host) = &host_id {
                        let input = matches!(command, TransportRequest::Application { .. });
                        next_request += 1;
                        send(
                            &session,
                            &Packet::Request {
                                node: id.clone(),
                                host: host.clone(),
                                request: next_request,
                                command,
                            },
                        )?;
                        if input {
                            continue;
                        }
                        status.lock().unwrap().request_message =
                            "Requested; waiting for host…".into();
                    }
                } else {
                    status.lock().unwrap().request_message =
                        "Wait for clock synchronization before requesting playback".into();
                }
                continue;
            }
            let reply = |accepted, message: &str| -> anyhow::Result<()> {
                if let Some((node, request)) = &requester {
                    send(
                        &session,
                        &Packet::RequestResult {
                            node: node.clone(),
                            host: id.clone(),
                            request: *request,
                            accepted,
                            message: message.into(),
                        },
                    )?;
                }
                Ok(())
            };
            if let Command::Group(g) = command {
                if g < 8 {
                    group = g;
                    status.lock().unwrap().my_group = g;
                }
                continue;
            }
            if !options.host {
                continue;
            }
            if !peers.values().any(|(_, r, _)| *r) {
                reply(false, "Waiting for a synchronized follower")?;
                status.lock().unwrap().message = "Waiting for a synchronized follower".into();
                continue;
            }
            let (index, alternating, plan) = match command {
                Command::Play(i, trade) => (Some(i), trade, None),
                Command::Pause => (
                    None,
                    status.lock().unwrap().alternating,
                    performance.clone(),
                ),
                Command::Perform(i, p) => (Some(i), false, Some(p)),
                Command::Group(_) | Command::Request(_) => unreachable!(),
            };
            if alternating && index.is_some() && peers.values().filter(|(_, r, _)| *r).count() != 1
            {
                reply(false, "Trade bars needs exactly one ready guest; use Perform groups for three or more players")?;
                status.lock().unwrap().message = "Trade bars needs exactly one ready guest".into();
                continue;
            }
            if index.is_some_and(|i| crate::portable::playback_song(i).is_none()) {
                reply(false, "Unknown song")?;
                continue;
            }
            if let (Some(i), Some(plan)) = (index, &plan) {
                let score = crate::portable::playback_timeline(i)?;
                if plan.validate(&score).is_err()
                    || group as usize >= plan.groups.len()
                    || peers
                        .values()
                        .any(|(_, ready, g)| *ready && *g as usize >= plan.groups.len())
                {
                    reply(
                        false,
                        "Assign every participant to an arrangement group first",
                    )?;
                    status.lock().unwrap().message =
                        "Assign every participant to an arrangement group first".into();
                    continue;
                }
                let mut counts = vec![0usize; plan.groups.len()];
                counts[group as usize] = 1;
                for (_, ready, g) in peers.values() {
                    if *ready {
                        counts[*g as usize] += 1;
                    }
                }
                if counts.contains(&0) {
                    reply(false, "Every arrangement group needs a ready player")?;
                    status.lock().unwrap().message =
                        "Every arrangement group needs a ready player".into();
                    continue;
                }
            }
            sequence += 1;
            let at = clock.now() + LEAD_MS;
            let hash = index
                .and_then(crate::session::song_hash)
                .unwrap_or_default();
            // Preload and arm before publishing the common deadline.
            {
                let mut e = audio.lock().unwrap();
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                if plan.is_some() {
                    e.net_arrange(
                        sequence,
                        index,
                        clock.deadline(at),
                        plan.clone(),
                        group as usize,
                    )?;
                } else {
                    e.net_arm(
                        sequence,
                        index,
                        clock.deadline(at),
                        alternating.then_some(0),
                    )?;
                }
            }
            send(
                &session,
                &Packet::Control {
                    target: None,
                    position_ms: 0.,
                    paused: false,
                    host: id.clone(),
                    sequence,
                    at,
                    index,
                    hash,
                    alternating,
                    performance: plan.clone(),
                },
            )?;
            reply(true, "Host scheduled the request for everyone")?;
            {
                let mut s = status.lock().unwrap();
                s.sequence = sequence;
                s.alternating = alternating;
                s.group_performance = plan.is_some();
            }
            performance = plan;
            if index.is_some() {
                joining.clear();
            } // A start includes the song; a pause alone cannot initialize a new peer.
            log::info!(
                "e_midi scheduled seq={} role=host index={:?} lead_ms={}",
                sequence,
                index,
                LEAD_MS
            );
        }
        // Snapshot audio first, then release it before publishing status. The UI
        // must never contend with an audio -> status / status -> audio cycle.
        let ((seq, pos, started), (bar, audible), cue, playback_group, part, catching_up) = {
            let mut e = audio.lock().unwrap();
            (
                e.net_telemetry(),
                e.net_bar_state(),
                e.net_cue(),
                e.net_group(),
                e.net_part(),
                e.net_join_pending(),
            )
        };
        if options.host && !joining.is_empty() {
            joining.retain(|node| peers.contains_key(node));
            let join_state = audio.lock().unwrap().net_join_state(LEAD_MS);
            if let Some((sequence, index, position_ms, playing)) = join_state {
                let at = clock.now() + LEAD_MS;
                let alternating = status.lock().unwrap().alternating;
                for node in joining.drain() {
                    send(
                        &session,
                        &Packet::Control {
                            target: Some(node.clone()),
                            position_ms,
                            paused: !playing,
                            host: id.clone(),
                            sequence,
                            at,
                            index: Some(index),
                            hash: crate::session::song_hash(index).unwrap_or_default(),
                            alternating,
                            performance: performance.clone(),
                        },
                    )?;
                    log::info!("e_midi catch-up node={node} seq={sequence} position_ms={position_ms:.1} playing={playing}");
                }
            }
        }
        {
            let mut s = status.lock().unwrap();
            s.bar = bar;
            s.audible = audible;
            s.playback_group = playback_group;
            s.part = part;
            s.catching_up = catching_up;
            if catching_up {
                s.drift_ms = None;
            }
            s.turn = cue.unwrap_or_else(|| {
                if s.alternating {
                    if bar % 2 == 0 {
                        "Host"
                    } else {
                        "Guest"
                    }
                } else {
                    "Together"
                }
                .into()
            });
            if (s.alternating || s.group_performance) && seq > 0 && last_bar != Some((seq, bar)) {
                last_bar = Some((seq, bar));
                log::info!(
                    "e_midi bar role={} seq={} bar={} turn={} audible={}",
                    if options.host { "host" } else { "follower" },
                    seq,
                    bar + 1,
                    s.turn,
                    audible
                );
            }
        }
        if let Some((seq, error)) = started {
            status.lock().unwrap().start_error_ms = Some(error);
            log::info!(
                "e_midi started role={} seq={} scheduler_error_ms={:.3}",
                if options.host { "host" } else { "follower" },
                seq,
                error
            );
            if !options.host {
                if let Some(host) = &host_id {
                    send(
                        &session,
                        &Packet::Started {
                            node: id.clone(),
                            host: host.clone(),
                            sequence: seq,
                            error_ms: error,
                        },
                    )?;
                }
            }
        }
        if options.host {
            // Repeat the latest revision for packet loss and late joiners, even at rest.
            let state = status.lock().unwrap();
            let latest = state.selection.latest;
            let fast = state.live.take(latest, clock.now());
            let stamp = state.selection.snapshot.as_ref().map(|s| s.at);
            let changed = stamp != sent_snapshot
                && (latest.is_some_and(|cue| cue.revision != sent_revision)
                    || last_selection.elapsed() >= Duration::from_millis(10));
            let snapshot = if changed || last_selection.elapsed() >= Duration::from_secs(1) {
                state.selection.snapshot.clone()
            } else {
                None
            };
            drop(state);
            if let Some(cue) = latest {
                if let Some(update) = fast {
                    send(
                        &session,
                        &Packet::Application {
                            host: id.clone(),
                            cue,
                            live: true,
                            snapshot: Some(update),
                        },
                    )?;
                }
                if cue.revision != sent_revision
                    || changed
                    || last_selection.elapsed() >= Duration::from_secs(1)
                {
                    send(
                        &session,
                        &Packet::Application {
                            host: id.clone(),
                            cue,
                            live: false,
                            snapshot,
                        },
                    )?;
                    sent_snapshot = stamp;
                    sent_revision = cue.revision;
                    last_selection = Instant::now();
                }
            }
        }
        if !options.host && estimate.ready() {
            if let Some(host) = &host_id {
                let live = status.lock().unwrap().live.clone();
                let application_ready = live.acknowledged();
                if application_ready != last_application_ack {
                    let (rtt, offset) = estimate.best().unwrap();
                    send(
                        &session,
                        &Packet::ready(
                            id.clone(),
                            host.clone(),
                            group,
                            rtt,
                            offset,
                            live.delivery_ms(),
                            application_ready,
                        ),
                    )?;
                    last_application_ack = application_ready;
                }
            }
        }
        if last_tick.elapsed() >= Duration::from_millis(500) {
            last_tick = Instant::now();
            if options.host {
                send(
                    &session,
                    &Packet::Announce {
                        host: id.clone(),
                        catalog: catalog.clone(),
                    },
                )?;
                send(
                    &session,
                    &Packet::Progress {
                        host: id.clone(),
                        sequence: seq,
                        position_ms: pos,
                        at: clock.now(),
                        playing: audio.lock().unwrap().net_running(),
                    },
                )?;
            } else if let Some(host) = &host_id {
                send(
                    &session,
                    &Packet::Ping {
                        node: id.clone(),
                        host: host.clone(),
                        t0: clock.now(),
                    },
                )?;
            }
        }
        drop(audio);
        if last_report.elapsed() >= Duration::from_secs(5) {
            last_report = Instant::now();
            log::info!(
                "e_midi telemetry {}",
                serde_json::to_string(&*status.lock().unwrap())?
            );
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    session.close().wait().map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok(())
}

#[cfg(feature = "zeroconf-discovery")]
pub(crate) fn advertise(port: u16, stop: Arc<AtomicBool>, status: Arc<Mutex<Status>>) {
    std::thread::spawn(move || {
        use zeroconf::{prelude::*, MdnsService, ServiceType, TxtRecord};
        let result = (|| -> zeroconf::Result<()> {
            let mut service = MdnsService::new(ServiceType::new("e-midi", "tcp")?, port);
            service.set_name("Visible Dave music");
            let mut txt = TxtRecord::new();
            txt.insert("protocol", "emidi-sync-v1")?;
            service.set_txt_record(txt);
            let registered = status.clone();
            service.set_registered_callback(Box::new(move |result, _| {
                log::info!("e_midi Zeroconf registration: {:?}", result);
                registered.lock().unwrap().discovery = match result {
                    Ok(s) => format!("Advertised {}", s.name()),
                    Err(e) => format!("Zeroconf registration failed: {e}"),
                };
            }));
            let event_loop = service.register()?;
            while !stop.load(Ordering::Relaxed) {
                event_loop.poll(Duration::from_millis(50))?;
            }
            Ok(())
        })();
        if let Err(error) = result {
            log::warn!("e_midi Zeroconf failed: {error}");
            status.lock().unwrap().discovery =
                format!("Zeroconf: {error}; manual address still available");
        }
    });
}
#[cfg(not(feature = "zeroconf-discovery"))]
pub(crate) fn advertise(_: u16, _: Arc<AtomicBool>, _: Arc<Mutex<Status>>) {}
#[cfg(feature = "zeroconf-discovery")]
fn discover(stop: &AtomicBool) -> anyhow::Result<String> {
    use zeroconf::{prelude::*, BrowserEvent, MdnsBrowser, ServiceType};
    let (tx, rx) = mpsc::sync_channel(16);
    let mut browser =
        MdnsBrowser::new(ServiceType::new("e-midi", "tcp").map_err(|e| anyhow::anyhow!("{e}"))?);
    browser.set_service_callback(Box::new(move |result, _| {
        if let Ok(BrowserEvent::Add(s)) = result {
            if s.txt().as_ref().and_then(|t| t.get("protocol")).as_deref() != Some("emidi-sync-v1")
            {
                return;
            }
            let a = s.address();
            let a = if a.contains(':') {
                format!("[{a}]")
            } else {
                a.clone()
            };
            log::info!(
                "e_midi Zeroconf found name={} address={} port={}",
                s.name(),
                a,
                s.port()
            );
            let _ = tx.try_send(format!("tcp/{a}:{}", s.port()));
        }
    }));
    let event_loop = browser
        .browse_services()
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let started = Instant::now();
    while !stop.load(Ordering::Relaxed) && started.elapsed() < Duration::from_secs(15) {
        event_loop
            .poll(Duration::from_millis(50))
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        if let Ok(endpoint) = rx.try_recv() {
            return Ok(endpoint);
        }
    }
    anyhow::bail!("No Zeroconf host found; use a manual endpoint")
}
#[cfg(not(feature = "zeroconf-discovery"))]
fn discover(_: &AtomicBool) -> anyhow::Result<String> {
    anyhow::bail!("Resolve _e-midi._tcp with the platform DNS-SD API, then pass its TCP endpoint")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lan_application_readiness_changes_while_audio_is_idle() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let a = Arc::new(Mutex::new(Engine::default()));
        let b = Arc::new(Mutex::new(Engine::default()));
        let host = Handle::start(
            Arc::downgrade(&a),
            Options {
                port,
                advertise: false,
                ..Options::host()
            },
        );
        let wait = |condition: &dyn Fn() -> bool| {
            let deadline = Instant::now() + Duration::from_secs(10);
            while !condition() {
                assert!(Instant::now() < deadline, "{:?}", host.status());
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        wait(&|| !host.status().browser_endpoint.is_empty());
        let guest = Handle::start(
            Arc::downgrade(&b),
            Options::join(Some(format!("tcp/127.0.0.1:{port}"))),
        );
        wait(&|| host.status().ready == 1);
        for token in [Some(17), Some(18), None] {
            guest.status().live.acknowledge(token);
            wait(&|| host.status().application_ready == token);
        }
    }

    #[test]
    fn late_native_and_web_participants_get_targeted_position_without_host_restart() {
        use tungstenite::{client::IntoClientRequest, Message};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let engine = Arc::new(Mutex::new(Engine::default()));
        let host = Handle::start(
            Arc::downgrade(&engine),
            Options {
                port,
                advertise: false,
                ..Options::host()
            },
        );
        let wait = |condition: &dyn Fn() -> bool| {
            let start = Instant::now();
            while !condition() && start.elapsed() < Duration::from_secs(10) {
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(condition());
        };
        wait(&|| !host.status().browser_endpoint.is_empty());
        // Simulate an established output timeline already three seconds into a song.
        {
            let mut e = engine.lock().unwrap();
            e.net_arm(7, Some(0), Instant::now() - Duration::from_secs(3), None)
                .unwrap();
            e.render_at(Instant::now());
        }
        host.status.lock().unwrap().sequence = 7;
        let late_engine = Arc::new(Mutex::new(Engine::default()));
        let late = Handle::start(
            Arc::downgrade(&late_engine),
            Options::join(Some(format!("tcp/127.0.0.1:{port}"))),
        );
        wait(&|| late.status().sequence == 7);
        assert_eq!(
            host.status().sequence,
            7,
            "catch-up must not create a new shared sequence"
        );
        assert_eq!(engine.lock().unwrap().net_position().0, 7);
        let (deadline, target) = {
            let e = late_engine.lock().unwrap();
            e.net_test_join_target()
        };
        assert!(
            target > 5.,
            "late join should seek ahead, not start at zero: {target}"
        );
        late_engine.lock().unwrap().render_at(deadline);
        let guest_position = late_engine.lock().unwrap().net_test_position();
        assert!((guest_position - target).abs() < 0.01);

        let mut req = host
            .status()
            .browser_endpoint
            .into_client_request()
            .unwrap();
        req.headers_mut()
            .insert("Origin", "http://127.0.0.1:8766".parse().unwrap());
        let stream = std::net::TcpStream::connect(("127.0.0.1", port + 1)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let (mut ws, _) = tungstenite::client(req, stream).unwrap();
        let host_id = loop {
            if let Message::Text(text) = ws.read().unwrap() {
                if let Packet::Announce { host, .. } = serde_json::from_str(&text).unwrap() {
                    break host;
                }
            }
        };
        ws.send(Message::Text(
            serde_json::to_string(&Packet::Ready {
                node: "late-web".into(),
                host: host_id,
                delivery_ms: None,
                application_ready: None,
                rtt: 1.,
                offset: 0.,
                group: 1,
            })
            .unwrap()
            .into(),
        ))
        .unwrap();
        loop {
            if let Message::Text(text) = ws.read().unwrap() {
                if let Packet::Control {
                    target: Some(node),
                    sequence,
                    position_ms,
                    paused,
                    ..
                } = serde_json::from_str(&text).unwrap()
                {
                    assert_eq!(node, "late-web");
                    assert_eq!(sequence, 7);
                    assert!(position_ms > 5000.);
                    assert!(!paused);
                    break;
                }
            }
        }
        assert_eq!(host.status().sequence, 7);
        assert_eq!(
            late.status().sequence,
            7,
            "targeted web snapshot must not restart an existing native peer"
        );
    }
    #[test]
    fn browser_requests_are_host_scheduled_acknowledged_and_validated() {
        use tungstenite::{client::IntoClientRequest, Message};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let engine = Arc::new(Mutex::new(Engine::default()));
        let host = Handle::start(
            Arc::downgrade(&engine),
            Options {
                port,
                advertise: false,
                ..Options::host()
            },
        );
        let started = Instant::now();
        while host.status().browser_endpoint.is_empty()
            && started.elapsed() < Duration::from_secs(8)
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        let endpoint = host.status().browser_endpoint;
        assert!(!endpoint.is_empty());
        let connect = || {
            let mut req = endpoint.clone().into_client_request().unwrap();
            req.headers_mut()
                .insert("Origin", "http://127.0.0.1:8766".parse().unwrap());
            let stream = std::net::TcpStream::connect(("127.0.0.1", port + 1)).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(4)))
                .unwrap();
            tungstenite::client(req, stream).unwrap().0
        };
        let mut ws = connect();
        let host_id = loop {
            if let Message::Text(text) = ws.read().unwrap() {
                if let Packet::Announce { host, .. } = serde_json::from_str(&text).unwrap() {
                    break host;
                }
            }
        };
        let write = |ws: &mut tungstenite::WebSocket<std::net::TcpStream>, packet: Packet| {
            ws.send(Message::Text(
                serde_json::to_string(&packet).unwrap().into(),
            ))
            .unwrap();
        };
        let result = |ws: &mut tungstenite::WebSocket<std::net::TcpStream>, request| loop {
            if let Message::Text(text) = ws.read().unwrap() {
                if let Packet::RequestResult {
                    request: r,
                    accepted,
                    message,
                    ..
                } = serde_json::from_str(&text).unwrap()
                {
                    if r == request {
                        break (accepted, message);
                    }
                }
            }
        };
        let request = |number, command| Packet::Request {
            node: "web-request-test".into(),
            host: host_id.clone(),
            request: number,
            command,
        };
        write(&mut ws, request(1, TransportRequest::Play { index: 0 }));
        assert!(
            !result(&mut ws, 1).0,
            "unready participants cannot control the host"
        );
        let ready = || Packet::Ready {
            node: "web-request-test".into(),
            host: host_id.clone(),
            delivery_ms: None,
            application_ready: None,
            rtt: 1.,
            offset: 0.,
            group: 1,
        };
        write(&mut ws, ready());
        for (number, data) in [(10, "drag"), (10, "duplicate"), (11, "bang")] {
            write(
                &mut ws,
                request(number, TransportRequest::Application { data: data.into() }),
            );
        }
        let until = Instant::now() + Duration::from_secs(2);
        for expected in ["drag", "bang"] {
            loop {
                if let Some((node, data)) = host.status().live.take_input() {
                    assert_eq!(node, "web-request-test");
                    assert_eq!(data, expected);
                    break;
                }
                assert!(Instant::now() < until, "missing viewer input");
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        write(&mut ws, request(2, TransportRequest::Play { index: 0 }));
        assert!(result(&mut ws, 2).0);
        assert_eq!(host.status().sequence, 1);
        write(&mut ws, request(2, TransportRequest::Play { index: 0 }));
        assert!(
            !result(&mut ws, 2).0,
            "duplicate request must not restart everyone"
        );
        assert_eq!(host.status().sequence, 1);
        for (number, command) in [
            (3, TransportRequest::Pause),
            (
                4,
                TransportRequest::Perform {
                    index: 0,
                    parts: [1, 2],
                    bars: 4,
                },
            ),
        ] {
            std::thread::sleep(Duration::from_millis(800));
            write(&mut ws, ready());
            write(&mut ws, request(number, command));
            assert!(result(&mut ws, number).0);
        }
        assert_eq!(host.status().sequence, 3);
        assert!(host.status().group_performance);
        let mut other = connect();
        write(
            &mut other,
            Packet::Ready {
                node: "second-browser".into(),
                host: host_id.clone(),
                delivery_ms: None,
                application_ready: None,
                rtt: 1.,
                offset: 0.,
                group: 1,
            },
        );
        std::thread::sleep(Duration::from_millis(800));
        write(&mut ws, ready());
        write(
            &mut ws,
            request(5, TransportRequest::TradeBars { index: 0 }),
        );
        let (accepted, reason) = result(&mut ws, 5);
        assert!(!accepted);
        assert!(reason.contains("exactly one"), "{reason}");
        assert_eq!(host.status().sequence, 3);
    }
    #[test]
    fn group_arrangement_reaches_multiple_guests_in_one_group() {
        check_group_arrangement(0);
    }
    #[test]
    fn independent_hosts_get_unique_random_ports() {
        let engines: Vec<_> = (0..2)
            .map(|_| Arc::new(Mutex::new(Engine::default())))
            .collect();
        let hosts: Vec<_> = engines
            .iter()
            .map(|e| {
                Handle::start(
                    Arc::downgrade(e),
                    Options {
                        advertise: false,
                        ..Options::host()
                    },
                )
            })
            .collect();
        let started = Instant::now();
        while hosts.iter().any(|h| h.status().browser_endpoint.is_empty())
            && started.elapsed() < Duration::from_secs(5)
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        let first = hosts[0].status();
        let second = hosts[1].status();
        assert!(first.native_port > 0 && second.native_port > 0);
        assert_ne!(first.native_port, second.native_port);
        assert!(!first.browser_endpoint.is_empty() && !second.browser_endpoint.is_empty());
        assert_ne!(
            first.browser_endpoint.split("/?").next(),
            second.browser_endpoint.split("/?").next()
        );
    }
    #[cfg(feature = "pd")]
    #[test]
    fn new_host_continues_local_pd_and_new_guest_catches_up() {
        let start = Instant::now();
        let engine = Arc::new(Mutex::new(Engine::default()));
        {
            let mut e = engine.lock().unwrap();
            e.net_arm(
                0,
                Some(crate::pd::MIDI_SONGS),
                start - Duration::from_secs(5),
                None,
            )
            .unwrap();
            e.render_at(start);
        }
        let host = Handle::start(
            Arc::downgrade(&engine),
            Options {
                advertise: false,
                ..Options::host()
            },
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        while host.status().native_port == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let guest_engine = Arc::new(Mutex::new(Engine::default()));
        let guest = Handle::start(
            Arc::downgrade(&guest_engine),
            Options::join(Some(format!("tcp/127.0.0.1:{}", host.status().native_port))),
        );
        let deadline = Instant::now() + Duration::from_secs(12);
        while guest.status().start_error_ms.is_none() && Instant::now() < deadline {
            let now = Instant::now();
            engine.lock().unwrap().render_at(now);
            guest_engine.lock().unwrap().render_at(now);
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(
            guest.status().start_error_ms.is_some(),
            "{:?}",
            guest.status()
        );
        let position = engine.lock().unwrap().net_test_position();
        let joined = guest_engine.lock().unwrap().net_test_position();
        assert!(position > 7., "Host must continue its existing score");
        assert!((position - joined).abs() < 0.03);
        assert_eq!(
            host.status().sequence,
            1,
            "Connecting must not restart the host"
        );
    }
    #[cfg(feature = "pd")]
    #[test]
    fn pd_group_arrangement_reaches_multiple_guests_in_one_group() {
        check_group_arrangement(crate::pd::MIDI_SONGS);
    }
    fn check_group_arrangement(index: usize) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let engines: Vec<_> = (0..3)
            .map(|_| Arc::new(Mutex::new(Engine::default())))
            .collect();
        let host = Handle::start(
            Arc::downgrade(&engines[0]),
            Options {
                port,
                advertise: false,
                ..Options::host()
            },
        );
        let guests: Vec<_> = engines[1..]
            .iter()
            .map(|e| {
                Handle::start(
                    Arc::downgrade(e),
                    Options::join(Some(format!("tcp/127.0.0.1:{port}"))),
                )
            })
            .collect();
        let started = Instant::now();
        while host.status().group_counts[1] < 2 && started.elapsed() < Duration::from_secs(12) {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(host.status().group_counts[0], 1);
        assert_eq!(host.status().group_counts[1], 2);
        let score = crate::portable::parse_midi(embedded_songs()[index].bytes).unwrap();
        host.perform(
            index,
            crate::arrangement::Arrangement::call_response(&score, [1, 2], 1).unwrap(),
        );
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(5) {
            let now = Instant::now();
            for e in &engines {
                e.lock().unwrap().render_at(now);
            }
            if guests
                .iter()
                .all(|g| g.status().group_performance && g.status().start_error_ms.is_some())
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(host.status().group_performance);
        for g in &guests {
            let s = g.status();
            assert_eq!(s.sequence, 1);
            assert!(s.group_performance && s.start_error_ms.is_some(), "{s:?}");
            assert_eq!(s.my_group, 1);
        }
    }
    #[test]
    fn ntp_estimate_uses_lowest_round_trip_and_rejects_invalid_samples() {
        let mut e = Estimate::default();
        for _ in 0..3 {
            e.observe(1000., 1105., 1106., 1011.);
        }
        assert!(e.ready());
        assert_eq!(e.best(), Some((10., 100.)));
        e.observe(2000., 2200., 2201., 2201.);
        assert_eq!(e.best(), Some((10., 100.)));
        e.observe(0., f64::NAN, 0., 1.);
        assert_eq!(e.samples.len(), 4);
    }
    #[test]
    fn song_and_catalog_hashes_are_stable_and_distinct() {
        assert_eq!(
            hash(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(catalog().len(), 64);
        assert_ne!(
            hash(embedded_songs()[0].bytes),
            hash(embedded_songs()[1].bytes)
        );
    }
    #[test]
    fn scheduled_pcm_waits_for_the_predicted_output_deadline() {
        let mut e = Engine::default();
        let at = Instant::now() + Duration::from_millis(100);
        e.net_arm(1, Some(0), at, None).unwrap();
        assert_eq!(e.render_at(at - Duration::from_micros(1)), 0.);
        assert_eq!(e.net_position().1, 0.);
        e.render_at(at + Duration::from_micros(10));
        let (_, _, ack) = e.net_telemetry();
        assert!((ack.unwrap().1 - 0.01).abs() < 0.001);
        e.net_arm(2, None, at + Duration::from_secs(1), None)
            .unwrap();
        assert_eq!(e.render_at(at + Duration::from_secs(1)), 0.);
    }
    #[test]
    fn leaving_session_cancels_an_armed_start() {
        let mut e = Engine::default();
        let at = Instant::now() + Duration::from_millis(100);
        e.net_arm(1, Some(0), at, None).unwrap();
        e.net_cancel();
        assert_eq!(e.render_at(at + Duration::from_secs(1)), 0.);
        assert!(!e.net_running());
        assert!(e.net_telemetry().2.is_none());
    }
    #[test]
    fn real_zenoh_tcp_peers_exchange_clock_and_scheduled_commands() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let a = Arc::new(Mutex::new(Engine::default()));
        let b = Arc::new(Mutex::new(Engine::default()));
        let host = Handle::start(
            Arc::downgrade(&a),
            Options {
                port,
                advertise: false,
                ..Options::host()
            },
        );
        let follower = Handle::start(
            Arc::downgrade(&b),
            Options::join(Some(format!("tcp/127.0.0.1:{port}"))),
        );
        let start = Instant::now();
        while host.status().ready == 0 && start.elapsed() < Duration::from_secs(12) {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(
            host.status().ready,
            1,
            "host={:?}, follower={:?}",
            host.status(),
            follower.status()
        );
        let selection = host.publish(1, 5, 300).unwrap();
        assert!(host.take_due().is_none());
        assert!(!host.snapshot(selection.revision, "early".into()));
        assert!(host.session_deadline(selection.at).is_some());
        assert!(host.session_deadline(f64::NAN).is_none());
        assert!(host.session_deadline(selection.at + 6000.).is_none());
        let start = Instant::now();
        while follower.take_due() != Some(selection) {
            assert!(
                start.elapsed() < Duration::from_secs(4),
                "{:?}",
                follower.status()
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(follower.session_clock().unwrap().host_ms >= selection.at);
        assert_eq!(follower.status().sequence, 0);
        assert!(!b.lock().unwrap().net_running());
        // The estimated follower clock may cross the deadline slightly
        // before the host, particularly under heavy build load.
        while host.session_clock().unwrap().host_ms < selection.at {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(host.snapshot(selection.revision, "frame".into()));
        let start = Instant::now();
        loop {
            if let Some((cue, snap)) = follower.take_snapshot() {
                assert_eq!(cue, selection);
                assert_eq!(snap.data, "frame");
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(4));
            std::thread::sleep(Duration::from_millis(10));
        }
        // Back-to-back controls must bypass the old quarter-second limiter.
        assert!(host.session_clock().unwrap().rtt_ms.is_finite());
        let mut delays = Vec::new();
        for i in 0..6 {
            let data = format!("D1{i}");
            let sent = Instant::now();
            assert!(host.snapshot(selection.revision, data.clone()));
            loop {
                if let Some((cue, snap)) = follower.take_snapshot() {
                    assert_eq!(cue, selection);
                    assert_eq!(snap.data, data);
                    delays.push(sent.elapsed());
                    break;
                }
                assert!(sent.elapsed() < Duration::from_secs(2));
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        delays.sort();
        eprintln!("Loopback application delays {delays:?}");
        assert!(delays[3] < Duration::from_millis(200), "{delays:?}");
        // Bypass both UI polls and verify that the peer reports actual
        // delivery age on its next clock refresh.
        let (tx, rx) = std::sync::mpsc::channel();
        follower.status().live.listen(
            selection.revision,
            Arc::new(move |data, age| {
                if data != "D1urgent" {
                    return false;
                }
                tx.send(age).is_ok()
            }),
        );
        host.status()
            .live
            .publish(selection.revision, "D1urgent".into());
        let age = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!((0.0..500.).contains(&age));
        let timeout = Instant::now() + Duration::from_secs(3);
        while host.status().control_delivery_ms.is_none() {
            assert!(Instant::now() < timeout);
            std::thread::sleep(Duration::from_millis(10));
        }
        host.trade_bars(0);
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(4) {
            let now = Instant::now();
            a.lock().unwrap().render_at(now);
            b.lock().unwrap().render_at(now);
            if host.status().sequence == 1
                && follower.status().sequence == 1
                && follower.status().start_error_ms.is_some()
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(follower.status().sequence, 1);
        assert!(host.status().alternating && follower.status().alternating);
        assert!(
            follower.status().start_error_ms.is_some(),
            "{:?}",
            follower.status()
        );
        assert_eq!(a.lock().unwrap().net_position().0, 1);
        assert_eq!(b.lock().unwrap().net_position().0, 1);
    }
}
