//! Browser follower for the same e_midi session protocol used over native Zenoh.
use crate::{
    arrangement::Arrangement,
    portable::Timeline,
    session::{catalog, Estimate, Packet, TransportRequest},
};
use std::{cell::RefCell, rc::Rc};
use wasm_bindgen::{prelude::*, JsCast};
use web_sys::{Event, MessageEvent, WebSocket};

#[wasm_bindgen(module = "/src/ble_transport.js")]
extern "C" {
    #[wasm_bindgen(catch,js_name=bleSessionSocket)]
    fn ble_socket() -> Result<WebSocket, JsValue>;
    #[wasm_bindgen(js_name=bleBridgeDevices)]
    pub(crate) fn ble_bridge_devices() -> js_sys::Array;
    #[wasm_bindgen(js_name=bleBridgeSelectionPending)]
    pub(crate) fn ble_bridge_selection_pending() -> bool;
    #[wasm_bindgen(js_name=selectBleBridge)]
    pub(crate) fn select_ble_bridge(id: &str);
}

#[wasm_bindgen(module = "/src/browser_audio.js")]
extern "C" {
    #[wasm_bindgen(js_name=networkNow)]
    fn now() -> f64;
    #[wasm_bindgen(js_name=networkAudioReady)]
    fn audio_ready() -> bool;
    #[wasm_bindgen(js_name=observeNetworkDrift)]
    fn observe_drift(error_ms: f64);
    #[wasm_bindgen(js_name=stopNetworkAudio)]
    fn stop_audio();
    #[wasm_bindgen(js_name=scheduleNetworkSong)]
    fn schedule(
        data: &js_sys::Float32Array,
        duration: f32,
        at: f64,
        parts: &js_sys::Float32Array,
        intervals: &js_sys::Float64Array,
        position: f64,
        playing: bool,
    ) -> f64;
    #[wasm_bindgen(js_name=pauseNetworkAt)]
    fn pause(at: f64) -> f64;
    #[wasm_bindgen(js_name=heardPosition)]
    fn position() -> f64;
    #[wasm_bindgen(js_name=networkStartPending)]
    fn start_pending() -> bool;
}
#[derive(Clone, Default)]
pub struct Status {
    pub transport: String,
    pub catching_up: bool,
    pub request_message: String,
    pub sequence: u64,
    pub audible: bool,
    pub playback_group: Option<u8>,
    pub part: String,
    pub active: bool,
    pub ready: bool,
    pub my_group: u8,
    pub bar: usize,
    pub turn: String,
    pub message: String,
    pub drift_ms: Option<f64>,
    pub selected: usize,
}
struct State {
    socket: WebSocket,
    id: String,
    host: Option<String>,
    catalog: String,
    estimate: Estimate,
    selection: crate::session::Selection,
    last_ping: f64,
    last_seen: f64,
    sequence: u64,
    announced_ready: bool,
    last_ready_ms: f64,
    acknowledgement: Option<(u32, f64)>,
    status: Status,
    score: Option<Timeline>,
    plan: Option<Arrangement>,
    alternating: bool,
    next_request: u64,
}
impl State {
    fn send(&self, packet: &Packet) {
        if self.socket.ready_state() == WebSocket::OPEN {
            if let Ok(bytes) = crate::session_codec::encode(packet) {
                let _ = self.socket.send_with_u8_array(&bytes);
            }
        }
    }
    fn report_ready(&mut self, current: f64) {
        if !self.status.ready {
            return;
        }
        let (Some(host), Some((rtt, offset))) = (&self.host, self.estimate.best()) else {
            return;
        };
        self.send(&Packet::ready(
            self.id.clone(),
            host.clone(),
            self.status.my_group,
            rtt,
            offset,
            None,
            self.acknowledgement.map(|(token, _)| token),
        ));
        self.announced_ready = true;
        self.last_ready_ms = current;
    }
    fn leave(&mut self) {
        self.acknowledgement = None;
        if let Some(host) = &self.host {
            self.send(&Packet::Leave {
                node: self.id.clone(),
                host: host.clone(),
            });
        }
        self.announced_ready = false;
    }
    // A stale estimate is not a transport disconnect. Keep the identity,
    // current playback and cue revision while collecting fresh samples.
    fn refresh_ble_clock(&mut self, current: f64) {
        if self.status.transport == "BLE" && self.host.is_some() && current - self.last_seen > 5000.
        {
            self.estimate = Estimate::default();
            self.status.ready = false;
            self.status.drift_ms = None;
            self.announced_ready = false;
            self.acknowledgement = None;
            self.status.message = "BLE connected · resynchronizing clock".into();
        }
    }
    fn receive(&mut self, packet: Packet) {
        let received = now();
        self.refresh_ble_clock(received);
        match packet {
            Packet::Application {
                host,
                cue,
                live,
                snapshot,
            } if self.host.as_ref() == Some(&host) && self.estimate.ready() => {
                self.selection.accept(
                    cue,
                    snapshot,
                    received + self.estimate.best().unwrap().1,
                    live,
                );
            }
            Packet::RequestResult {
                node,
                host,
                request,
                accepted,
                message,
            } if node == self.id
                && self.host.as_ref() == Some(&host)
                && request == self.next_request =>
            {
                self.status.request_message = format!(
                    "{}: {message}",
                    if accepted {
                        "Accepted"
                    } else {
                        "Host declined"
                    }
                );
            }
            Packet::Announce { host, catalog } => {
                if catalog != self.catalog {
                    self.status.message = "Song catalog mismatch; update both viewers".into();
                    return;
                }
                if self.host.as_ref().is_none_or(|id| id == &host) {
                    if self.host.is_none() || self.status.transport != "BLE" {
                        self.last_seen = received;
                    }
                    self.host = Some(host);
                }
            }
            Packet::Pong {
                node,
                host,
                t0,
                t1,
                t2,
            } if node == self.id && self.host.as_ref() == Some(&host) => {
                if !(0. ..=500.).contains(&((received - t0) - (t2 - t1))) {
                    return;
                }
                self.last_seen = received;
                self.estimate.observe(t0, t1, t2, received);
                self.status.ready = self.estimate.ready() && audio_ready();
                if let Some((rtt, _)) = self.estimate.best() {
                    self.status.message = format!(
                        "{} · {} RTT {rtt:.1} ms",
                        self.status.transport,
                        if self.status.ready {
                            "Clock ready"
                        } else if self.estimate.ready() {
                            "Clock ready · following views only"
                        } else {
                            "Measuring clock"
                        }
                    );
                    if self.status.ready
                        && (self.status.transport != "BLE"
                            || !self.announced_ready
                            || received - self.last_ready_ms >= 2000.)
                    {
                        self.report_ready(received);
                    }
                }
            }
            Packet::Control {
                target,
                position_ms,
                paused,
                host,
                sequence,
                at,
                index,
                hash: remote,
                alternating,
                performance,
            } if self.host.as_ref() == Some(&host)
                && target.as_ref().is_none_or(|node| node == &self.id)
                && (sequence > self.sequence
                    || (target.is_some() && sequence == self.sequence)) =>
            {
                if !self.status.ready || !at.is_finite() {
                    return;
                }
                let offset = self.estimate.best().unwrap().1;
                let local = at - offset;
                if !(-250. ..=5000.).contains(&(local - now())) {
                    return;
                }
                let result = (|| -> anyhow::Result<f64> {
                    let Some(index) = index else {
                        return Ok(pause(local));
                    };
                    anyhow::ensure!(
                        crate::session::song_hash(index).as_deref() == Some(remote.as_str()),
                        "Song hash mismatch"
                    );
                    #[cfg(feature = "pd")]
                    super::browser::configure_network_song(index)?;
                    let score = crate::portable::playback_timeline(index)?;
                    anyhow::ensure!(
                        position_ms.is_finite()
                            && position_ms >= 0.
                            && position_ms <= score.duration as f64 * 1000. + 1.,
                        "Invalid join position"
                    );
                    let group = self.status.my_group as usize;
                    self.status.playback_group = Some(group as u8);
                    let parts = if let Some(plan) = &performance {
                        plan.validate(&score)?;
                        anyhow::ensure!(
                            group < plan.groups.len(),
                            "Choose a group in this arrangement"
                        );
                        plan.groups[group].parts.clone()
                    } else {
                        score.parts.iter().map(|p| p.id).collect()
                    };
                    let mut intervals: Vec<f64> = Vec::new();
                    for (bar, &begin) in score.bar_starts.iter().enumerate() {
                        let end = score
                            .bar_starts
                            .get(bar + 1)
                            .copied()
                            .unwrap_or(score.duration as f64)
                            .min(score.duration as f64);
                        if begin >= end {
                            continue;
                        }
                        let enabled = performance
                            .as_ref()
                            .map_or(!alternating || bar % 2 == 1, |p| {
                                p.cue_at(bar).groups.contains(&group)
                            });
                        if enabled {
                            if intervals
                                .last()
                                .is_some_and(|last| (*last - begin).abs() < 1e-7)
                            {
                                *intervals.last_mut().unwrap() = end;
                            } else {
                                intervals.extend([begin, end]);
                            }
                        }
                    }
                    let mut data = Vec::with_capacity(score.notes.len() * 7);
                    for n in &score.notes {
                        data.extend([
                            n.start,
                            n.duration,
                            n.channel as f32,
                            n.key as f32,
                            n.velocity as f32,
                            n.program as f32,
                            n.part as f32,
                        ]);
                    }
                    let part_data: Vec<_> = parts.iter().map(|p| *p as f32).collect();
                    self.status.part = if parts.len() == score.parts.len() {
                        "Full score".into()
                    } else {
                        score
                            .parts
                            .iter()
                            .filter(|p| parts.contains(&p.id))
                            .map(|p| crate::portable::part_display_name(&p.name))
                            .collect::<Vec<_>>()
                            .join(" + ")
                    };
                    let error = schedule(
                        &js_sys::Float32Array::from(data.as_slice()),
                        score.duration,
                        local,
                        &js_sys::Float32Array::from(part_data.as_slice()),
                        &js_sys::Float64Array::from(intervals.as_slice()),
                        position_ms / 1000.,
                        !paused,
                    );
                    anyhow::ensure!(
                        error.is_finite(),
                        "Audio is not enabled; click Join groups, then start again on the host"
                    );
                    self.status.selected = index;
                    self.score = Some(score);
                    self.plan = performance;
                    self.alternating = alternating;
                    Ok(error)
                })();
                match result {
                    Ok(error_ms) => {
                        self.sequence = sequence;
                        self.status.sequence = sequence;
                        self.send(&Packet::Started {
                            node: self.id.clone(),
                            host,
                            sequence,
                            error_ms,
                        });
                    }
                    Err(e) => self.status.message = e.to_string(),
                }
            }
            Packet::Progress {
                host,
                sequence,
                position_ms,
                at,
                playing,
            } if self.host.as_ref() == Some(&host)
                && sequence == self.sequence
                && sequence > 0
                && position_ms.is_finite()
                && at.is_finite() =>
            {
                if start_pending() {
                    self.status.drift_ms = None;
                    return;
                }
                if let Some((_, offset)) = self.estimate.best() {
                    let age = now() + offset - at;
                    let drift = position() * 1000. - (position_ms + if playing { age } else { 0. });
                    self.status.drift_ms = Some(drift);
                    if playing && (0. ..=1500.).contains(&age) {
                        observe_drift(drift);
                    }
                }
            }
            _ => {}
        }
    }
    fn poll(&mut self) {
        // Preserve the transport's disconnect reason until the user retries.
        if !self.status.active {
            return;
        }
        self.status.catching_up = start_pending();
        let current = now();
        self.refresh_ble_clock(current);
        if self
            .acknowledgement
            .is_some_and(|(_, at)| current - at >= 2000.)
        {
            self.acknowledgement = None;
            self.report_ready(current);
        }
        if !audio_ready() {
            self.status.ready = false;
            if self.announced_ready {
                self.leave();
            }
        }
        if self.status.transport != "BLE" && self.host.is_some() && current - self.last_seen > 5000.
        {
            self.leave();
            self.host = None;
            self.estimate = Estimate::default();
            self.selection = Default::default();
            self.sequence = 0;
            self.status.ready = false;
            stop_audio();
            self.status.message = "Host disconnected; waiting".into();
        }
        if current - self.last_ping > 500. {
            self.last_ping = current;
            if let Some(host) = &self.host {
                self.send(&Packet::Ping {
                    node: self.id.clone(),
                    host: host.clone(),
                    t0: current,
                });
            }
        }
        if let Some(score) = &self.score {
            let bar = score.bar_at(position());
            self.status.bar = bar;
            self.status.audible =
                self.plan
                    .as_ref()
                    .map_or(!self.alternating || bar % 2 == 1, |p| {
                        p.cue_at(bar).groups.contains(
                            &(self.status.playback_group.unwrap_or(self.status.my_group) as usize),
                        )
                    });
            self.status.turn = self.plan.as_ref().map_or_else(
                || {
                    if self.alternating {
                        if bar % 2 == 0 {
                            "Host".into()
                        } else {
                            "Guest".into()
                        }
                    } else {
                        "Together".into()
                    }
                },
                |p| p.cue_at(bar).name.clone(),
            );
        }
    }
}
pub(crate) struct Client {
    state: Rc<RefCell<State>>,
    _message: Closure<dyn FnMut(MessageEvent)>,
    _open: Closure<dyn FnMut(Event)>,
    _error: Closure<dyn FnMut(Event)>,
    _close: Closure<dyn FnMut(Event)>,
}
impl Client {
    pub(crate) fn connect(endpoint: &str, group: u8, participate: bool) -> Result<Self, JsValue> {
        let ble = endpoint == "ble://music";
        let socket = if ble {
            ble_socket()?
        } else {
            let socket = WebSocket::new(endpoint)?;
            socket.set_binary_type(web_sys::BinaryType::Arraybuffer);
            socket
        };
        let state = Rc::new(RefCell::new(State {
            socket: socket.clone(),
            id: format!(
                "{}-web-{}-{}",
                if participate { "app1" } else { "view1" },
                js_sys::Date::now(),
                js_sys::Math::random()
            ),
            host: None,
            catalog: catalog(),
            estimate: Estimate::default(),
            selection: Default::default(),
            last_ping: 0.,
            last_seen: now(),
            sequence: 0,
            announced_ready: false,
            last_ready_ms: 0.,
            acknowledgement: None,
            status: Status {
                transport: if ble { "BLE" } else { "LAN" }.into(),
                active: true,
                my_group: group,
                message: "Connecting".into(),
                ..Default::default()
            },
            score: None,
            plan: None,
            alternating: false,
            next_request: 0,
        }));
        let weak = Rc::downgrade(&state);
        let message = Closure::wrap(Box::new(move |e: MessageEvent| {
            if let Some(s) = weak.upgrade() {
                if ble {
                    let data = e.data();
                    if data.is_instance_of::<js_sys::Float64Array>() {
                        let times = js_sys::Float64Array::new(&data);
                        let mut state = s.borrow_mut();
                        if let Some(host) = state.host.clone() {
                            let node = state.id.clone();
                            state.receive(Packet::Pong {
                                node,
                                host,
                                t0: times.get_index(0),
                                t1: times.get_index(1),
                                t2: times.get_index(2),
                            });
                        }
                    } else if data.is_instance_of::<js_sys::Uint8Array>() {
                        let bytes = js_sys::Uint8Array::new(&data).to_vec();
                        if let Ok(packet) = crate::ble_codec::BlePacket::decode(&bytes) {
                            if !matches!(packet, crate::ble_codec::BlePacket::Pong { .. }) {
                                s.borrow_mut().receive(packet.into());
                            }
                        }
                    }
                } else if let Ok(buffer) = e.data().dyn_into::<js_sys::ArrayBuffer>() {
                    if buffer.byte_length() as usize <= crate::session_codec::MAX_FRAME {
                        let bytes = js_sys::Uint8Array::new(&buffer).to_vec();
                        if let Ok(packet) = crate::session_codec::decode(&bytes) {
                            s.borrow_mut().receive(packet);
                        }
                    }
                }
            }
        }) as Box<dyn FnMut(_)>);
        socket.set_onmessage(Some(message.as_ref().unchecked_ref()));
        let weak = Rc::downgrade(&state);
        let open = Closure::wrap(Box::new(move |_: Event| {
            if let Some(s) = weak.upgrade() {
                s.borrow_mut().status.message = "Connected; waiting for host".into();
            }
        }) as Box<dyn FnMut(_)>);
        socket.set_onopen(Some(open.as_ref().unchecked_ref()));
        let weak = Rc::downgrade(&state);
        let error = Closure::wrap(Box::new(move |event: Event| {
            if let Some(s) = weak.upgrade() {
                let mut s = s.borrow_mut();
                s.status.ready = false;
                s.status.message = if ble {
                    format!(
                        "BLE: {}",
                        js_sys::Reflect::get(event.as_ref(), &"message".into())
                            .ok()
                            .and_then(|v| v.as_string())
                            .unwrap_or_else(|| "Clock connection failed".into())
                    )
                } else {
                    "Connection failed: use a fresh native join link and allow local network access"
                        .into()
                };
            }
        }) as Box<dyn FnMut(_)>);
        socket.set_onerror(Some(error.as_ref().unchecked_ref()));
        let weak = Rc::downgrade(&state);
        let close = Closure::wrap(Box::new(move |_: Event| {
            if let Some(s) = weak.upgrade() {
                let mut s = s.borrow_mut();
                s.status.active = false;
                s.status.ready = false;
                if !s.status.message.starts_with("Connection failed:")
                    && !s.status.message.starts_with("BLE:")
                {
                    s.status.message = if ble {
                        "BLE clock disconnected; pair again"
                    } else {
                        "Disconnected; copy a fresh native join link, then use Connection…"
                    }
                    .into();
                }
                stop_audio();
            }
        }) as Box<dyn FnMut(_)>);
        socket.set_onclose(Some(close.as_ref().unchecked_ref()));
        Ok(Self {
            state,
            _message: message,
            _open: open,
            _error: error,
            _close: close,
        })
    }
    pub(crate) fn poll(&mut self) -> Status {
        let mut s = self.state.borrow_mut();
        s.poll();
        s.status.clone()
    }
    pub(crate) fn acknowledge(&self, token: Option<u32>) {
        let mut s = self.state.borrow_mut();
        if !crate::session::participates(&s.id) || !s.status.ready {
            return;
        }
        let current = now();
        let changed = s.acknowledgement.map(|(id, _)| id) != token;
        s.acknowledgement = token.map(|id| (id, current));
        if changed {
            s.report_ready(current);
        }
    }
    pub(crate) fn session_clock(&self) -> Option<crate::session::SessionClock> {
        let s = self.state.borrow();
        if !s.status.active {
            return None;
        }
        let current = now();
        if s.status.transport == "BLE" && current - s.last_seen > 5000. {
            return None;
        }
        s.estimate.sample(current)
    }
    pub(crate) fn take_snapshot(
        &self,
    ) -> Option<(
        crate::session::ApplicationCue,
        crate::session::ApplicationSnapshot,
    )> {
        self.session_clock()?;
        self.state.borrow_mut().selection.take_snapshot()
    }
    pub(crate) fn take_due(&self) -> Option<crate::session::ApplicationCue> {
        let now = self.session_clock()?.host_ms;
        self.state.borrow_mut().selection.take_due(now)
    }
    pub(crate) fn status(&self) -> Status {
        self.state.borrow().status.clone()
    }
    pub(crate) fn set_group(&self, group: u8) {
        if group < 8 {
            self.state.borrow_mut().status.my_group = group;
            self.state.borrow_mut().announced_ready = false;
        }
    }
    pub(crate) fn request(&self, command: TransportRequest) {
        let mut s = self.state.borrow_mut();
        if !s.status.ready || s.socket.ready_state() != WebSocket::OPEN {
            s.status.request_message = "Join and synchronize before requesting transport".into();
            return;
        }
        if let Some(host) = s.host.clone() {
            let input = matches!(command, TransportRequest::Application { .. });
            s.next_request += 1;
            s.send(&Packet::Request {
                node: s.id.clone(),
                host,
                request: s.next_request,
                command,
            });
            if input {
                return;
            }
            s.status.request_message = "Requested; waiting for host…".into();
        }
    }
}
impl Drop for Client {
    fn drop(&mut self) {
        let mut s = self.state.borrow_mut();
        s.leave();
        s.socket.set_onmessage(None);
        s.socket.set_onopen(None);
        s.socket.set_onerror(None);
        s.socket.set_onclose(None);
        let _ = s.socket.close();
        stop_audio();
    }
}
