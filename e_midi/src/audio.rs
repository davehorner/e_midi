//! Bounded PCM synthesis for desktop and Android, without a MIDI output device.
#[cfg(test)]
use crate::portable::parse_midi;
use crate::portable::{embedded_songs, PlaybackNote, Timeline};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

const VOICES: usize = 32;
struct Voice {
    note: PlaybackNote,
    phase: f32,
    began: f64,
    step: f32,
    amplitude: f32,
    released: bool,
}
impl Voice {
    fn new(note: PlaybackNote, position: f64, rate: f64) -> Self {
        let hz = 440. * 2f32.powf((note.key as f32 - 69.) / 12.);
        Self {
            note,
            phase: (((position - note.start as f64).max(0.) as f32) * hz).fract(),
            began: note.start as f64,
            step: hz / rate as f32,
            amplitude: 0.07 * (note.velocity as f32 / 127.).powf(1.5),
            released: false,
        }
    }
}
#[cfg(feature = "network")]
struct Scheduled {
    position: Option<f64>,
    at: Instant,
    pause: bool,
    sequence: u64,
}
pub(crate) struct Engine {
    cue: Option<crate::cue::Cue>,
    meter: crate::metering::Meter,
    stereo: [f32; 2],
    #[cfg(feature = "pd")]
    backend: pd_runtime::Backend,
    #[cfg(feature = "pd")]
    pd: Option<pd_runtime::native::Engine>,
    #[cfg(feature = "pd")]
    pd_elapsed: u64,
    #[cfg(feature = "pd")]
    pd_last: [f32; 2],
    timeline: Option<Timeline>,
    assigned: Option<crate::portable::AssignedSong>,
    voices: Vec<Voice>,
    cursor: usize,
    position: f64,
    rate: f64,
    playing: bool,
    muted: bool,
    volume: f32,
    transpose: i8,
    pitch_ratio: f32,
    selected: usize,
    error: Option<String>,
    #[cfg(feature = "network")]
    scheduled: Option<Scheduled>,
    #[cfg(feature = "network")]
    net_sequence: u64,
    #[cfg(feature = "network")]
    drift_slew: crate::session::DriftSlew,
    #[cfg(feature = "network")]
    acoustic_probe_at: Option<Instant>,
    #[cfg(feature = "network")]
    acoustic_output_delay_ms: f64,
    #[cfg(feature = "network")]
    net_ack: Option<(u64, f64)>,
    #[cfg(feature = "network")]
    net_last_frame: Option<Instant>,
    #[cfg(feature = "network")]
    net_turn: Option<u8>,
    #[cfg(feature = "network")]
    performance: Option<(crate::arrangement::Arrangement, usize)>,
    #[cfg(feature = "audio-ipc")]
    events: Option<mpsc::SyncSender<e_midi_shared::ipc::Event>>,
    #[cfg(feature = "audio-ipc")]
    ipc_status: String,
}
impl Default for Engine {
    fn default() -> Self {
        Self {
            cue: None,
            #[cfg(feature = "pd")]
            backend: pd_runtime::Backend::Synth,
            #[cfg(feature = "pd")]
            pd: None,
            #[cfg(feature = "pd")]
            pd_elapsed: 0,
            #[cfg(feature = "pd")]
            pd_last: [0.; 2],
            meter: Default::default(),
            stereo: [0.; 2],
            timeline: None,
            assigned: None,
            voices: Vec::with_capacity(VOICES),
            cursor: 0,
            position: 0.,
            rate: 48_000.,
            playing: false,
            muted: false,
            volume: 0.4,
            transpose: 0,
            pitch_ratio: 1.,
            selected: 0,
            error: None,
            #[cfg(feature = "network")]
            scheduled: None,
            #[cfg(feature = "network")]
            net_sequence: 0,
            #[cfg(feature = "network")]
            drift_slew: Default::default(),
            #[cfg(feature = "network")]
            acoustic_probe_at: None,
            #[cfg(feature = "network")]
            acoustic_output_delay_ms: 0.,
            #[cfg(feature = "network")]
            net_ack: None,
            #[cfg(feature = "network")]
            net_last_frame: None,
            #[cfg(feature = "network")]
            net_turn: None,
            #[cfg(feature = "network")]
            performance: None,
            #[cfg(feature = "audio-ipc")]
            events: None,
            #[cfg(feature = "audio-ipc")]
            ipc_status: String::new(),
        }
    }
}
impl Engine {
    fn set_playing(&mut self, playing: bool) {
        #[cfg(feature = "network")]
        if self.playing != playing {
            self.net_last_frame = None;
        }
        #[cfg(feature = "audio-ipc")]
        if self.playing != playing {
            for voice in self.voices.iter().filter(|v| !v.released) {
                emit(&self.events, &voice.note, playing);
            }
        }
        #[cfg(feature = "network")]
        if !playing {
            self.drift_slew.reset();
        }
        self.playing = playing;
        if !playing {
            self.meter.reset();
        }
    }
    fn load(&mut self, index: usize) -> anyhow::Result<()> {
        #[cfg(feature = "pd")]
        if let Some(song) = crate::pd::assigned_file(index) {
            self.assign(song)?;
            self.selected = index;
            self.set_playing(false);
            return Ok(());
        }
        #[cfg(feature = "network")]
        {
            self.net_turn = None;
            self.performance = None;
        }
        let timeline = crate::portable::playback_timeline(index)?;
        #[cfg(feature = "pd")]
        {
            self.pd = crate::pd::engine(index, self.rate as u32).map_err(anyhow::Error::msg)?;
            self.backend = if self.pd.is_some() {
                pd_runtime::Backend::Pd
            } else {
                pd_runtime::Backend::Synth
            };
            self.pd_elapsed = 0;
            self.pd_last = [0.; 2];
            if let Some(pd) = &mut self.pd {
                pd.transpose(self.transpose);
            }
        }
        self.timeline = Some(timeline);
        self.assigned = None;
        self.selected = index;
        self.reset();
        self.playing = false;
        self.error = None;
        Ok(())
    }
    fn assign(&mut self, song: crate::portable::AssignedSong) -> anyhow::Result<()> {
        let timeline = song.timeline()?;
        #[cfg(not(feature = "pd"))]
        anyhow::ensure!(
            song.format()? == crate::portable::SongFormat::Midi,
            "Enable e_midi's pd feature to play .pd files"
        );
        #[cfg(feature = "pd")]
        let pd = crate::pd::assigned_engine(&song, self.rate as u32).map_err(anyhow::Error::msg)?;
        self.reset();
        #[cfg(feature = "pd")]
        {
            self.backend = if pd.is_some() {
                pd_runtime::Backend::Pd
            } else {
                pd_runtime::Backend::Synth
            };
            self.pd = pd;
            self.pd_elapsed = 0;
            self.pd_last = [0.; 2];
        }
        self.timeline = Some(timeline);
        self.assigned = Some(song);
        self.playing = true;
        self.error = None;
        Ok(())
    }
    fn reset(&mut self) {
        #[cfg(feature = "network")]
        {
            self.drift_slew.reset();
            self.scheduled = None;
            self.net_last_frame = None;
            self.net_ack = None;
        }
        self.position = 0.;
        self.cursor = 0;
        self.clear_voices();
    }
    fn clear_voices(&mut self) {
        #[cfg(feature = "pd")]
        if let Some(pd) = &mut self.pd {
            pd.clear();
        }
        #[cfg(feature = "audio-ipc")]
        for voice in &self.voices {
            emit(&self.events, &voice.note, false);
        }
        self.voices.clear();
    }
    #[cfg(any(test, not(feature = "network")))]
    fn sample(&mut self) -> f32 {
        let sample = self.score_sample();
        self.mix_cue(sample)
    }
    fn mix_cue(&mut self, mut sample: f32) -> f32 {
        if let Some(cue) = &mut self.cue {
            if let Some(value) = cue.sample(self.rate) {
                let value = if self.muted { 0. } else { value * self.volume };
                sample = (sample + value).clamp(-1., 1.);
                for channel in &mut self.stereo {
                    *channel = (*channel + value).clamp(-1., 1.);
                }
            } else {
                self.cue = None;
            }
        }
        sample
    }
    fn score_sample(&mut self) -> f32 {
        if !self.playing {
            self.stereo = [0.; 2];
            return 0.;
        }
        let Some(timeline) = &self.timeline else {
            return 0.;
        };
        if self.position >= timeline.duration as f64 {
            self.playing = false;
            self.clear_voices();
            self.stereo = [0.; 2];
            return 0.;
        }
        while self.cursor < timeline.notes.len()
            && timeline.notes[self.cursor].start as f64 <= self.position
        {
            let n = &timeline.notes[self.cursor];
            if (n.start + n.duration) as f64 <= self.position {
                self.cursor += 1;
                continue;
            }
            if self.voices.len() == VOICES {
                #[cfg(feature = "audio-ipc")]
                emit(&self.events, &self.voices[0].note, false);
                self.voices.remove(0);
            }
            #[cfg(feature = "audio-ipc")]
            emit(&self.events, n, true);
            #[cfg(feature = "pd")]
            if self.backend == pd_runtime::Backend::Pd {
                #[cfg(feature = "network")]
                let allowed = self
                    .performance
                    .as_ref()
                    .is_none_or(|(p, g)| p.groups[*g].parts.contains(&n.part));
                #[cfg(not(feature = "network"))]
                let allowed = true;
                if allowed {
                    if let Some(pd) = &mut self.pd {
                        pd.note(
                            n.key,
                            n.velocity,
                            ((n.start + n.duration) as f64 - self.position) as f32,
                            n.program,
                            n.channel,
                        );
                    }
                }
            }
            self.voices.push(Voice::new(*n, self.position, self.rate));
            self.cursor += 1;
        }
        let mut sum = 0.;
        self.voices.retain_mut(|v| {
            let age = (self.position - v.began) as f32;
            let length = v
                .note
                .duration
                .min(if v.note.channel == 9 { 0.09 } else { 12. });
            if age >= length && !v.released {
                #[cfg(feature = "audio-ipc")]
                emit(&self.events, &v.note, false);
                v.released = true;
            }
            if age >= length + 0.3 {
                return false;
            }
            let attack = (age / 0.006).min(1.);
            let decay = 1. - 0.55 * (age / 0.12).min(1.);
            let release = (1. - ((age - length) / 0.3).clamp(0., 1.)).powi(2);
            let wave = match v.note.program / 8 {
                4 => (v.phase * std::f32::consts::TAU).sin(),
                7 => 2. * v.phase - 1.,
                _ => 1. - 4. * (v.phase - 0.5).abs(),
            };
            #[cfg(feature = "network")]
            let part_allowed = self
                .performance
                .as_ref()
                .is_none_or(|(p, g)| p.groups[*g].parts.contains(&v.note.part));
            #[cfg(not(feature = "network"))]
            let part_allowed = true;
            if part_allowed {
                sum += wave * attack * decay * release * v.amplitude;
            }
            v.phase = (v.phase + v.step * self.pitch_ratio).fract();
            true
        });
        #[cfg(feature = "network")]
        let transport_rate = self.drift_slew.advance(1. / self.rate);
        #[cfg(not(feature = "network"))]
        let transport_rate = 1.;
        self.stereo = [sum; 2];
        #[cfg(feature = "pd")]
        if self.backend == pd_runtime::Backend::Pd {
            if self.assigned.is_some() && !timeline.duration.is_finite() {
                // Device timestamps have nanosecond rounding. Quantize to the
                // nearest frame so a sub-frame error cannot repeat/skip samples.
                let target = (self.position * self.rate).round() as u64;
                for _ in 0..4 {
                    if self.pd_elapsed > target {
                        break;
                    }
                    self.pd_last = self.pd.as_mut().map_or([0.; 2], |pd| pd.next_stereo());
                    self.pd_elapsed += 1;
                }
                self.stereo = if self.pd_elapsed > target {
                    self.pd_last
                } else {
                    [0.; 2]
                };
            } else {
                self.stereo = self.pd.as_mut().map_or([0.; 2], |pd| pd.next_stereo());
            }
            sum = (self.stereo[0] + self.stereo[1]) * 0.5;
        }
        for value in &mut self.stereo {
            *value = if self.muted {
                0.
            } else {
                (*value * self.volume).clamp(-1., 1.)
            };
        }
        self.position += transport_rate / self.rate;
        if self.muted {
            0.
        } else {
            (sum * self.volume).clamp(-1., 1.)
        }
    }
}

/// One lazily opened audio stream; transport methods match the browser player.
pub struct Player {
    pub selected: usize,
    pub playing: bool,
    pub muted: bool,
    pub volume: u8,
    pub status: String,
    state: Arc<Mutex<Engine>>,
    worker: Option<mpsc::Sender<()>>,
    checked: Instant,
    #[cfg(feature = "network")]
    network: Option<crate::network::Handle>,
    #[cfg(feature = "network")]
    group_selections: [usize; 2],
    #[cfg(feature = "network")]
    group_bars: u16,
    #[cfg(feature = "network")]
    network_ui_key: String,
}
/// A weak transport handle suitable for platform lifecycle callbacks.
#[derive(Clone)]
pub struct PauseHandle(std::sync::Weak<Mutex<Engine>>);
impl PauseHandle {
    pub fn is_playing(&self) -> bool {
        self.0.upgrade().is_some_and(|s| s.lock().unwrap().playing)
    }
    pub fn pause(&self) {
        if let Some(state) = self.0.upgrade() {
            state.lock().unwrap().set_playing(false);
        }
    }
}
impl Default for Player {
    fn default() -> Self {
        Self {
            selected: 0,
            playing: false,
            muted: false,
            volume: 40,
            status: String::new(),
            state: Arc::new(Mutex::new(Engine::default())),
            worker: None,
            checked: Instant::now() - Duration::from_secs(1),
            #[cfg(feature = "network")]
            network: None,
            #[cfg(feature = "network")]
            group_selections: [0, 0],
            #[cfg(feature = "network")]
            group_bars: 4,
            #[cfg(feature = "network")]
            network_ui_key: String::new(),
        }
    }
}
impl Player {
    /// Schedule an audible calibration chirp on the existing output stream.
    #[cfg(feature = "network")]
    pub fn schedule_acoustic_probe(&mut self, at: Instant) -> anyhow::Result<()> {
        let lead = at.saturating_duration_since(Instant::now());
        anyhow::ensure!(
            (Duration::from_millis(50)..=Duration::from_secs(5)).contains(&lead),
            "Probe needs 50–5000 ms lead time"
        );
        {
            let mut state = self.state.lock().unwrap();
            anyhow::ensure!(!state.muted && state.volume > 0., "Output is muted");
            anyhow::ensure!(state.acoustic_probe_at.is_none(), "Probe already scheduled");
            state.acoustic_probe_at = Some(at);
        }
        self.start_worker();
        Ok(())
    }

    /// Current session host time in milliseconds, using the existing clock estimate.
    #[cfg(feature = "network")]
    pub fn acoustic_host_now_ms(&self) -> anyhow::Result<f64> {
        self.network
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("No clock session"))?
            .acoustic_host_now_ms()
    }

    /// Convert a future host clock timestamp to a local monotonic deadline.
    #[cfg(feature = "network")]
    pub fn acoustic_deadline(&self, host_ms: f64) -> anyhow::Result<Instant> {
        self.network
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("No clock session"))?
            .acoustic_deadline(host_ms)
    }

    /// Explicitly apply a measured differential output delay (follower minus host).
    /// Never pass a raw one-way microphone arrival time here. Zero clears calibration.
    #[cfg(feature = "network")]
    pub fn set_acoustic_output_delay_ms(&mut self, delay_ms: f64) -> anyhow::Result<()> {
        anyhow::ensure!(
            (-50. ..=50.).contains(&delay_ms),
            "Calibration must be within ±50 ms"
        );
        if delay_ms != 0. {
            let status = self
                .network
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("No clock session"))?
                .status();
            anyhow::ensure!(
                status.active && !status.host && status.ready > 0,
                "Requires a synchronized follower"
            );
        }
        let mut state = self.state.lock().unwrap();
        state.acoustic_output_delay_ms = delay_ms;
        state.drift_slew.reset();
        Ok(())
    }
    pub fn meters(&self) -> crate::metering::Levels {
        let s = self.state.lock().unwrap();
        if (s.playing || s.cue.is_some()) && !s.muted {
            s.meter.levels
        } else {
            Default::default()
        }
    }
    pub fn play_coin_cue(&mut self) {
        let cue = crate::cue::Cue::coin();
        self.state.lock().unwrap().cue = Some(cue);
        self.start_worker();
    }
    pub fn position_seconds(&self) -> f64 {
        self.state.lock().unwrap().position
    }

    /// Local identification pitch; leaves score timing and group membership intact.
    pub fn transpose(&self) -> i8 {
        self.state.lock().unwrap().transpose
    }
    pub fn cycle_transpose(&mut self) {
        let mut s = self.state.lock().unwrap();
        s.transpose = match s.transpose {
            0 => 12,
            12 => -12,
            _ => 0,
        };
        s.pitch_ratio = 2f32.powf(s.transpose as f32 / 12.);
        #[cfg(feature = "pd")]
        {
            let transpose = s.transpose;
            if let Some(pd) = &mut s.pd {
                pd.transpose(transpose);
            }
        }
    }
    #[cfg(feature = "network")]
    pub fn set_group(&mut self, group: u8) {
        if let Some(n) = &self.network {
            n.set_group(group);
        }
    }
    #[cfg(feature = "network")]
    pub fn group_settings(&self) -> (u16, [String; 2]) {
        let score = crate::portable::song_parts(self.selected);
        (
            self.group_bars,
            self.group_selections.map(|i| {
                if i == 0 {
                    "Full score".into()
                } else {
                    score.get(i - 1).map_or_else(
                        || "Full score".into(),
                        |p| crate::portable::part_display_name(&p.name),
                    )
                }
            }),
        )
    }
    #[cfg(feature = "network")]
    pub fn cycle_group_part(&mut self, group: usize) {
        if group < 2 {
            let count = crate::portable::song_parts(self.selected).len() + 1;
            self.group_selections[group] = (self.group_selections[group] + 1) % count;
        }
    }
    #[cfg(feature = "network")]
    pub fn cycle_group_bars(&mut self) {
        self.group_bars = match self.group_bars {
            1 => 2,
            2 => 4,
            4 => 8,
            _ => 1,
        };
    }
    #[cfg(feature = "network")]
    pub fn play_groups(&mut self) {
        if let Some(n) = &self.network {
            if !n.status().host {
                n.request(crate::session::TransportRequest::Perform {
                    index: self.selected,
                    parts: self.group_selections,
                    bars: self.group_bars,
                });
                return;
            }
        }
        let result = crate::portable::playback_timeline(self.selected).and_then(|s| {
            crate::arrangement::Arrangement::call_response(
                &s,
                self.group_selections,
                self.group_bars,
            )
        });
        match result {
            Ok(plan) => {
                if let Some(n) = &self.network {
                    n.perform(self.selected, plan);
                }
            }
            Err(e) => self.status = e.to_string(),
        }
    }
    #[cfg(feature = "network")]
    pub fn start_network(&mut self, options: crate::network::Options) {
        self.leave_network();
        // Guests wait for the host. A new host adopts its current transport.
        if !options.host {
            let mut state = self.state.lock().unwrap();
            state.set_playing(false);
            state.net_sequence = 0;
        }
        self.start_worker();
        self.network = Some(crate::network::Handle::start(
            Arc::downgrade(&self.state),
            options,
        ));
    }
    #[cfg(feature = "network")]
    pub fn leave_network(&mut self) {
        self.network = None;
        let mut state = self.state.lock().unwrap();
        state.acoustic_output_delay_ms = 0.;
        state.acoustic_probe_at = None;
        state.drift_slew.reset();
    }
    /// Join a clock session carried by an external message transport, such as BLE.
    #[cfg(feature = "network")]
    pub fn join_ble_transport(&mut self) -> crate::follower_transport::FollowerTransport {
        self.leave_network();
        {
            let mut state = self.state.lock().unwrap();
            state.set_playing(false);
            state.net_sequence = 0;
        }
        self.start_worker();
        let (handle, transport) =
            crate::network::Handle::start_external(Arc::downgrade(&self.state));
        self.network = Some(handle);
        transport
    }
    /// Attach a follower channel carrying clock probes and scheduled commands.
    #[cfg(feature = "network")]
    pub fn peer_transport(&self) -> anyhow::Result<crate::peer_transport::PeerTransport> {
        let network = self
            .network
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Start a music host first"))?;
        anyhow::ensure!(network.status().host, "Peer transports require a host");
        Ok(network.peer_transport())
    }
    #[cfg(feature = "network")]
    pub fn peer_host(&self) -> anyhow::Result<crate::peer_transport::PeerHost> {
        let network = self
            .network
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Start a music host first"))?;
        anyhow::ensure!(network.status().host, "Peer transports require a host");
        Ok(network.peer_host())
    }
    #[cfg(feature = "network")]
    pub fn network_status(&self) -> crate::network::Status {
        self.network
            .as_ref()
            .map_or_else(Default::default, |n| n.status())
    }
    #[cfg(feature = "network")]
    pub fn play_together(&mut self) {
        if let Some(n) = &self.network {
            if n.status().host {
                n.play(self.selected);
            } else {
                n.request(crate::session::TransportRequest::Play {
                    index: self.selected,
                });
            }
        }
    }
    #[cfg(feature = "network")]
    pub fn trade_bars(&mut self) {
        if let Some(n) = &self.network {
            if n.status().host {
                n.trade_bars(self.selected);
            } else {
                n.request(crate::session::TransportRequest::TradeBars {
                    index: self.selected,
                });
            }
        }
    }
    #[cfg(feature = "network")]
    pub fn pause_together(&mut self) {
        if let Some(n) = &self.network {
            if n.status().host {
                n.pause();
            } else {
                n.request(crate::session::TransportRequest::Pause);
            }
        }
    }
    pub fn pause_handle(&self) -> PauseHandle {
        PauseHandle(Arc::downgrade(&self.state))
    }
    /// Connect to the e_midi JSON event bus using iceoryx2 0.10.1.
    #[cfg(feature = "audio-ipc")]
    pub fn enable_ipc(&mut self) {
        self.enable_ipc_named(e_midi_shared::ipc::EMIDI_EVENTS_SERVICE);
    }
    /// Alternate service name for isolated sessions and interoperability tests.
    #[cfg(feature = "audio-ipc")]
    pub fn enable_ipc_named(&mut self, name: &str) {
        if self.state.lock().unwrap().events.is_some() {
            return;
        }
        let (tx, rx) = mpsc::sync_channel(256);
        self.state.lock().unwrap().events = Some(tx);
        self.start_worker();
        crate::audio_ipc::start(Arc::downgrade(&self.state), name.to_string(), rx);
    }
    #[cfg(feature = "audio-ipc")]
    pub fn ipc_status(&self) -> String {
        self.state.lock().unwrap().ipc_status.clone()
    }
    pub fn select(&mut self, index: usize) {
        #[cfg(feature = "network")]
        if self.network.as_ref().is_some_and(|n| !n.status().active) {
            self.network = None;
        }
        let index = if crate::portable::playback_song(index).is_some() {
            index
        } else {
            index.min(embedded_songs().len() - 1)
        };
        #[cfg(feature = "network")]
        if let Some(n) = &self.network {
            if n.status().host {
                n.play(index);
            } else {
                n.request(crate::session::TransportRequest::Play { index });
            }
            return;
        }
        #[cfg(feature = "network")]
        {
            self.group_selections = [0, 0];
        }
        let result = {
            let mut state = self.state.lock().unwrap();
            state.load(index).map(|_| state.set_playing(true))
        };
        if let Err(e) = result {
            self.state.lock().unwrap().error = Some(e.to_string());
        } else {
            self.start_worker();
        }
        self.refresh();
    }
    /// Assign and play MIDI or a standalone Pd patch; the extension selects DSP.
    /// Shared assignments reference matching files already embedded in puredata/.
    pub fn assign(&mut self, song: crate::portable::AssignedSong) -> anyhow::Result<()> {
        #[cfg(feature = "network")]
        if self.network.as_ref().is_some_and(|n| !n.status().active) {
            self.network = None;
        }
        #[cfg(feature = "network")]
        if let Some(network) = &self.network {
            #[cfg(feature = "pd")]
            {
                let index=crate::pd::embedded_assignment_index(&song).ok_or_else(||anyhow::anyhow!("Shared assignments must match files embedded in e_midi's puredata/ or midi/ folder"))?;
                network.assign_index(index);
                return Ok(());
            }
            #[cfg(not(feature = "pd"))]
            anyhow::bail!("Enable the pd feature for shared Pd file assignments");
        }
        self.state.lock().unwrap().assign(song)?;
        self.start_worker();
        self.refresh();
        Ok(())
    }
    pub fn assign_file(&mut self, path: impl AsRef<std::path::Path>) -> anyhow::Result<()> {
        self.assign(crate::portable::AssignedSong::from_file(path)?)
    }
    pub fn toggle(&mut self) {
        #[cfg(feature = "network")]
        if self.network.as_ref().is_some_and(|n| !n.status().active) {
            self.network = None;
        }
        #[cfg(feature = "network")]
        if let Some(n) = &self.network {
            let playing = self.state.lock().unwrap().playing;
            if n.status().host {
                if playing {
                    n.pause();
                } else {
                    n.play(self.selected);
                }
            } else {
                n.request(if playing {
                    crate::session::TransportRequest::Pause
                } else {
                    crate::session::TransportRequest::Play {
                        index: self.selected,
                    }
                });
            }
            return;
        }
        {
            let mut state = self.state.lock().unwrap();
            if state.timeline.is_none() {
                if let Err(e) = state.load(self.selected) {
                    state.error = Some(e.to_string());
                    self.status = e.to_string();
                    return;
                }
            }
            if state
                .timeline
                .as_ref()
                .is_some_and(|t| state.position >= t.duration as f64)
            {
                state.reset();
            }
            state.error = None;
            let playing = !state.playing;
            state.set_playing(playing);
        }
        self.start_worker();
        self.refresh();
    }
    pub fn pause(&mut self) {
        self.state.lock().unwrap().set_playing(false);
        self.refresh();
    }
    pub fn mute(&mut self) {
        self.muted = !self.muted;
        self.state.lock().unwrap().muted = self.muted;
    }
    pub fn change_volume(&mut self, delta: i16) {
        self.volume = (self.volume as i16 + delta).clamp(0, 100) as u8;
        self.state.lock().unwrap().volume = self.volume as f32 / 100.;
    }
    pub fn poll(&mut self) -> bool {
        let cue = self.state.lock().unwrap().cue.is_some();
        if self.checked.elapsed()
            < Duration::from_millis(if self.playing || cue { 50 } else { 400 })
        {
            return false;
        }
        self.checked = Instant::now();
        self.refresh()
    }
    fn refresh(&mut self) -> bool {
        #[cfg(feature = "network")]
        let network = self.network_status();
        #[cfg(feature = "network")]
        let network_changed = {
            let s = &network;
            let key = format!(
                "{:?}",
                (s.my_group, s.group_counts, &s.turn, s.group_performance)
            );
            let changed = key != self.network_ui_key;
            self.network_ui_key = key;
            changed
        };
        #[cfg(not(feature = "network"))]
        let network_changed = false;
        let state = self.state.lock().unwrap();
        #[allow(unused_mut)]
        let mut status = if let Some(error) = &state.error {
            format!("Audio: {error}")
        } else if let Some(t) = &state.timeline {
            format!(
                "{} {} / {}",
                if state.playing {
                    "Playing"
                } else if state.position >= t.duration as f64 {
                    "Finished"
                } else {
                    "Paused"
                },
                clock(state.position),
                clock(t.duration as f64)
            )
        } else {
            String::new()
        };
        #[cfg(feature = "audio-ipc")]
        if !state.ipc_status.is_empty() {
            status.push_str(&format!(" · {}", state.ipc_status));
        }
        #[cfg(feature = "network")]
        if self.network.is_some() {
            status.push_str(&format!(" · {}", network.message));
            if !network.request_message.is_empty() {
                status.push_str(&format!(" · {}", network.request_message));
            }
        }
        if let Some(song) = &state.assigned {
            status.push_str(&format!(" · {}", song.filename));
        }
        let changed = state.playing
            || state.cue.is_some()
            || network_changed
            || self.playing != state.playing
            || self.status != status
            || self.selected != state.selected;
        self.playing = state.playing;
        self.selected = state.selected;
        self.status = status;
        changed
    }
    fn start_worker(&mut self) {
        if self.worker.as_ref().is_some_and(|tx| tx.send(()).is_ok()) {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.worker = Some(tx);
        let state = self.state.clone();
        std::thread::spawn(move || {
            if let Err(e) = output(state.clone(), rx) {
                let mut s = state.lock().unwrap();
                s.error = Some(e.to_string());
                s.playing = false;
            }
        });
    }
}
fn clock(seconds: f64) -> String {
    if !seconds.is_finite() {
        return "live".into();
    }
    let s = seconds as u64;
    format!("{}:{:02}", s / 60, s % 60)
}
fn output(state: Arc<Mutex<Engine>>, rx: mpsc::Receiver<()>) -> anyhow::Result<()> {
    // A worker can be started ahead of playback (for example by the viewer's
    // IPC connection), warming the device with silence before the first effect.
    let device = cpal::default_host()
        .default_output_device()
        .ok_or_else(|| anyhow::anyhow!("No audio output device"))?;
    let supported = device.default_output_config()?;
    let config: cpal::StreamConfig = supported.into();
    {
        let mut engine = state.lock().unwrap();
        engine.rate = config.sample_rate as f64;
        #[cfg(feature = "pd")]
        if engine.backend == pd_runtime::Backend::Pd {
            let mut pd = if let Some(song) = &engine.assigned {
                crate::pd::assigned_engine(song, config.sample_rate)
            } else {
                crate::pd::engine(engine.selected, config.sample_rate)
            }
            .map_err(anyhow::Error::msg)?
            .ok_or_else(|| anyhow::anyhow!("Pd song missing"))?;
            pd.transpose(engine.transpose);
            engine.pd = Some(pd);
        }
    }
    let stream = match supported.sample_format() {
        cpal::SampleFormat::F32 => stream::<f32>(&device, &config, state.clone())?,
        cpal::SampleFormat::I16 => stream::<i16>(&device, &config, state.clone())?,
        cpal::SampleFormat::U16 => stream::<u16>(&device, &config, state.clone())?,
        other => anyhow::bail!("Unsupported audio sample format {other:?}"),
    };
    // Keep the device draining queued PCM after short sounds finish. Pausing
    // when the score ends can discard the entire first sound in its buffer.
    stream.play()?;
    loop {
        if state.lock().unwrap().error.is_some() {
            break;
        }
        if let Err(mpsc::RecvTimeoutError::Disconnected) =
            rx.recv_timeout(Duration::from_millis(40))
        {
            break;
        }
    }
    Ok(())
}

#[cfg(feature = "audio-ipc")]
fn emit(sender: &Option<mpsc::SyncSender<e_midi_shared::ipc::Event>>, n: &PlaybackNote, on: bool) {
    use e_midi_shared::ipc::{generate_event_id, Event};
    if let Some(tx) = sender {
        let timestamp = generate_event_id();
        let event = if on {
            Event::MidiNoteOn {
                channel: n.channel,
                pitch: n.key,
                velocity: n.velocity,
                timestamp,
            }
        } else {
            Event::MidiNoteOff {
                channel: n.channel,
                pitch: n.key,
                timestamp,
            }
        };
        let _ = tx.try_send(event);
    }
}

#[cfg(feature = "audio-ipc")]
impl Engine {
    pub(crate) fn ipc_error(&mut self, status: String) {
        self.ipc_status = status;
    }
    pub(crate) fn ipc_command(
        &mut self,
        event: e_midi_shared::ipc::Event,
    ) -> Vec<e_midi_shared::ipc::Event> {
        use e_midi_shared::ipc::{generate_event_id, Event, StateType};
        let timestamp = generate_event_id();
        let result = match event {
            Event::MidiCommandPlay { song_index, .. } => {
                if crate::portable::playback_song(song_index).is_none() {
                    return vec![];
                }
                self.load(song_index).map(|_| {
                    self.playing = true;
                })
            }
            Event::MidiCommandNext { .. } => self
                .load((self.selected + 1) % embedded_songs().len())
                .map(|_| {
                    self.playing = true;
                }),
            Event::MidiCommandPrevious { .. } => self
                .load((self.selected + embedded_songs().len() - 1) % embedded_songs().len())
                .map(|_| {
                    self.playing = true;
                }),
            Event::MidiCommandPause { .. } => {
                self.playing = false;
                self.clear_voices();
                Ok(())
            }
            Event::MidiCommandResume { .. } => {
                self.playing = self.timeline.is_some();
                Ok(())
            }
            Event::MidiCommandStop { .. } => {
                self.playing = false;
                self.reset();
                Ok(())
            }
            Event::MidiCommandSongListRequest { .. } => {
                return vec![Event::MidiSongListUpdated {
                    song_count: embedded_songs().len(),
                    timestamp,
                }]
            }
            Event::StateRequest {
                state_type: StateType::MidiPlayback,
                ..
            } => return vec![self.ipc_state()],
            _ => return vec![],
        };
        if let Err(error) = result {
            self.ipc_status = format!("IPC command: {error}");
            return vec![];
        }
        vec![
            if self.playing {
                Event::MidiPlaybackStarted {
                    song_index: self.selected,
                    song_name: crate::portable::playback_song(self.selected)
                        .map_or("Assigned patch", |s| s.title)
                        .into(),
                    timestamp,
                }
            } else {
                Event::MidiPlaybackPaused { timestamp }
            },
            self.ipc_state(),
        ]
    }
    pub(crate) fn ipc_state(&self) -> e_midi_shared::ipc::Event {
        use e_midi_shared::ipc::{generate_event_id, Event, MidiPlaybackState, StateType};
        let timestamp = generate_event_id();
        Event::StateResponse {
            state_type: StateType::MidiPlayback,
            timestamp,
            data: serde_json::to_vec(&MidiPlaybackState {
                is_playing: self.playing,
                current_song_index: Some(self.selected),
                current_song_name: crate::portable::playback_song(self.selected)
                    .map_or("Assigned patch", |s| s.title)
                    .into(),
                progress_ms: (self.position * 1000.) as u32,
                total_duration_ms: self
                    .timeline
                    .as_ref()
                    .map_or(0, |t| (t.duration * 1000.) as u32),
                tempo_bpm: 120,
                volume: if self.muted { 0. } else { self.volume },
                timestamp,
            })
            .unwrap_or_default(),
        }
    }
}
fn stream<T: cpal::SizedSample + cpal::FromSample<f32>>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    state: Arc<Mutex<Engine>>,
) -> Result<cpal::Stream, cpal::Error> {
    let channels = config.channels as usize;
    let errors = state.clone();
    device.build_output_stream(
        *config,
        move |data: &mut [T], info| {
            #[cfg(feature = "network")]
            let callback_at = Instant::now();
            // Patch loading and UI commands must never block the device's
            // realtime callback. Emit silence while the host swaps a score.
            let Ok(mut engine) = state.try_lock() else {
                data.fill(T::from_sample(0.));
                return;
            };
            #[cfg(feature = "network")]
            let start = {
                let ts = info.timestamp();
                let latency = ts
                    .playback
                    .checked_duration_since(ts.callback)
                    .filter(|d| *d <= Duration::from_millis(500))
                    .unwrap_or_default();
                callback_at + latency
            };
            #[cfg(not(feature = "network"))]
            let _ = info;
            for (index, frame) in data.chunks_mut(channels).enumerate() {
                #[cfg(feature = "network")]
                let sample = {
                    let at = start + Duration::from_secs_f64(index as f64 / engine.rate);
                    let mut sample = engine.render_at(at);
                    if let Some(probe_at) = engine.acoustic_probe_at {
                        if let Some(age) = at.checked_duration_since(probe_at) {
                            let seconds = age.as_secs_f64();
                            if seconds >= crate::acoustic_sync::PROBE_SECONDS {
                                engine.acoustic_probe_at = None;
                            } else if !engine.muted {
                                let click =
                                    crate::acoustic_sync::probe_sample(seconds) * engine.volume;
                                sample = (sample + click).clamp(-1., 1.);
                                for channel in &mut engine.stereo {
                                    *channel = (*channel + click).clamp(-1., 1.);
                                }
                            }
                        }
                    }
                    sample
                };
                #[cfg(not(feature = "network"))]
                let sample = {
                    let _ = index;
                    engine.sample()
                };
                let rate = engine.rate;
                let stereo = engine.stereo;
                engine.meter.push(stereo, rate);
                for (channel, value) in frame.iter_mut().enumerate() {
                    *value = T::from_sample(if channels == 1 {
                        sample
                    } else {
                        stereo[channel.min(1)]
                    });
                }
            }
        },
        move |error| {
            // AAudio keeps running and tunes its buffer after an xrun. Treating
            // that recoverable notification as fatal stopped the next Pd song.
            if error.kind() == cpal::ErrorKind::Xrun {
                return;
            }
            let mut state = errors.lock().unwrap();
            state.playing = false;
            state.error = Some(error.to_string());
        },
        None,
    )
}

#[cfg(feature = "network")]
impl Engine {
    pub(crate) fn net_cancel(&mut self) {
        self.acoustic_output_delay_ms = 0.;
        self.acoustic_probe_at = None;
        self.drift_slew.reset();
        if self.scheduled.as_ref().is_some_and(|s| !s.pause) {
            self.set_playing(false);
        }
        self.scheduled = None;
        self.net_ack = None;
        self.net_turn = None;
        self.performance = None;
    }
    pub(crate) fn net_disconnect_follower(&mut self) {
        self.net_cancel();
        self.set_playing(false);
    }
    pub(crate) fn net_adopt_host(&mut self) -> u64 {
        self.acoustic_output_delay_ms = 0.;
        self.acoustic_probe_at = None;
        #[cfg(feature = "pd")]
        if let Some(index) = self
            .assigned
            .as_ref()
            .and_then(crate::pd::embedded_assignment_index)
        {
            self.selected = index;
        }
        self.drift_slew.reset();
        self.scheduled = None;
        self.net_ack = None;
        self.net_turn = None;
        self.performance = None;
        self.net_sequence = if self.timeline.is_some() { 1 } else { 0 };
        self.net_sequence
    }
    #[cfg(test)]
    pub(crate) fn net_test_join_target(&self) -> (Instant, f64) {
        let scheduled = self.scheduled.as_ref().unwrap();
        (scheduled.at, scheduled.position.unwrap())
    }
    #[cfg(test)]
    pub(crate) fn net_test_position(&self) -> f64 {
        self.position
    }
    pub(crate) fn net_arm(
        &mut self,
        sequence: u64,
        index: Option<usize>,
        at: Instant,
        turn: Option<u8>,
    ) -> anyhow::Result<()> {
        self.drift_slew.reset();
        let pending_position = if index.is_none() {
            self.scheduled.as_ref().filter(|s| !s.pause).map(|s| {
                s.position.unwrap_or(0.) + at.saturating_duration_since(s.at).as_secs_f64()
            })
        } else {
            None
        };
        if let Some(i) = index {
            self.load(i)?;
            self.set_playing(true);
        }
        self.net_turn = turn;
        self.net_sequence = sequence;
        if index.is_none() && pending_position.is_some() {
            self.set_playing(false);
        }
        if index.is_none() && !self.playing && pending_position.is_none() {
            self.net_ack = Some((sequence, 0.));
            return Ok(());
        }
        self.scheduled = Some(Scheduled {
            position: pending_position,
            at,
            pause: index.is_none(),
            sequence,
        });
        Ok(())
    }
    pub(crate) fn net_observe_drift(&mut self, sequence: u64, error_ms: f64, host_playing: bool) {
        if sequence == self.net_sequence && self.playing && host_playing && self.scheduled.is_none()
        {
            self.drift_slew
                .observe(error_ms - self.acoustic_output_delay_ms);
        } else {
            self.drift_slew.reset();
        }
    }
    pub(crate) fn net_position(&self) -> (u64, f64) {
        let mut position = self.position * 1000.;
        if self.playing && self.scheduled.is_none() {
            if let Some(last) = self.net_last_frame {
                let now = Instant::now();
                position += self.drift_slew.factor()
                    * (if now >= last {
                        now.duration_since(last).as_secs_f64() * 1000.
                    } else {
                        -(last.duration_since(now).as_secs_f64() * 1000.)
                    } - 1000. / self.rate);
            }
        }
        (self.net_sequence, position.max(0.))
    }
    /// Position at a future output deadline, only when no shared transition is pending.
    pub(crate) fn net_join_state(&self, lead_ms: f64) -> Option<(u64, usize, f64, bool)> {
        let score = self.timeline.as_ref()?;
        if self.scheduled.is_some() || self.net_sequence == 0 {
            return None;
        }
        let (sequence, position) = self.net_position();
        let duration = score.duration as f64 * 1000.;
        let target = (position + if self.playing { lead_ms } else { 0. }).min(duration);
        Some((
            sequence,
            self.selected,
            target,
            self.playing && target < duration,
        ))
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn net_catch_up(
        &mut self,
        sequence: u64,
        index: usize,
        at: Instant,
        position_ms: f64,
        playing: bool,
        plan: Option<crate::arrangement::Arrangement>,
        group: usize,
        alternating: bool,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            position_ms.is_finite() && position_ms >= 0.,
            "Invalid join position"
        );
        let score = crate::portable::playback_timeline(index)?;
        anyhow::ensure!(
            position_ms <= score.duration as f64 * 1000. + 1.,
            "Join position is beyond the song"
        );
        self.net_arrange(sequence, Some(index), at, plan, group)?;
        self.net_turn = alternating.then_some(1);
        if let Some(s) = &mut self.scheduled {
            s.position = Some(position_ms / 1000.);
            s.pause = !playing;
        }
        if !playing {
            self.set_playing(false);
        }
        Ok(())
    }
    pub(crate) fn net_arrange(
        &mut self,
        sequence: u64,
        index: Option<usize>,
        at: Instant,
        plan: Option<crate::arrangement::Arrangement>,
        group: usize,
    ) -> anyhow::Result<()> {
        if let (Some(i), Some(p)) = (index, &plan) {
            let score = crate::portable::playback_timeline(i)?;
            p.validate(&score)?;
            anyhow::ensure!(
                group < p.groups.len(),
                "Device group is not in this arrangement"
            );
        }
        self.net_arm(sequence, index, at, None)?;
        if index.is_some() {
            self.performance = plan.map(|p| (p, group));
        }
        Ok(())
    }
    pub(crate) fn net_cue(&self) -> Option<String> {
        self.performance
            .as_ref()
            .map(|(p, _)| p.cue_at(self.net_bar_state().0).name.clone())
    }
    pub(crate) fn net_running(&self) -> bool {
        self.playing && self.scheduled.is_none()
    }
    pub(crate) fn net_join_pending(&self) -> bool {
        let scheduled = self
            .scheduled
            .as_ref()
            .is_some_and(|s| s.position.is_some() && !s.pause);
        #[cfg(feature = "pd")]
        if self.playing
            && self.assigned.is_some()
            && self
                .timeline
                .as_ref()
                .is_some_and(|t| !t.duration.is_finite())
            && self.pd_elapsed < (self.position * self.rate).floor() as u64
        {
            return true;
        }
        scheduled
    }
    pub(crate) fn net_group(&self) -> Option<u8> {
        self.performance.as_ref().map(|(_, group)| *group as u8)
    }
    pub(crate) fn net_part(&self) -> String {
        if let (Some((plan, group)), Some(score)) = (&self.performance, &self.timeline) {
            let ids = &plan.groups[*group].parts;
            if ids.len() == score.parts.len() {
                return "Full score".into();
            }
            return score
                .parts
                .iter()
                .filter(|p| ids.contains(&p.id))
                .map(|p| crate::portable::part_display_name(&p.name))
                .collect::<Vec<_>>()
                .join(" + ");
        }
        "Full score".into()
    }
    pub(crate) fn net_bar_state(&self) -> (usize, bool) {
        let bar = self
            .timeline
            .as_ref()
            .map_or(0, |t| t.bar_at(self.net_position().1 / 1000.));
        (
            bar,
            self.net_running()
                && self.net_turn.is_none_or(|turn| bar % 2 == turn as usize)
                && self
                    .performance
                    .as_ref()
                    .is_none_or(|(p, g)| p.cue_at(bar).groups.contains(g)),
        )
    }
    pub(crate) fn net_telemetry(&mut self) -> (u64, f64, Option<(u64, f64)>) {
        let (seq, pos) = self.net_position();
        (seq, pos, self.net_ack.take())
    }
    pub(crate) fn render_at(&mut self, at: Instant) -> f32 {
        // Device timestamps advance across missed callbacks too. Following only
        // rendered sample counts made Android hosts slow down after underruns.
        // Use a signed correction so callback jitter cannot accumulate a bias.
        if self.playing && self.scheduled.is_none() {
            if let Some(last) = self.net_last_frame {
                let gap = if at >= last {
                    at.duration_since(last).as_secs_f64()
                } else {
                    -(last.duration_since(at).as_secs_f64())
                };
                self.position =
                    (self.position + (gap - 1. / self.rate) * self.drift_slew.factor()).max(0.);
            }
        }
        if let Some(s) = &self.scheduled {
            if !s.pause && at < s.at {
                self.stereo = [0.; 2];
                return self.mix_cue(0.);
            }
            if at >= s.at {
                let s = self.scheduled.take().unwrap();
                let late = at.duration_since(s.at).as_secs_f64();
                if s.pause {
                    if let Some(position) = s.position {
                        self.position = position;
                    }
                    self.set_playing(false);
                } else {
                    let late = s.position.unwrap_or(0.) + late;
                    self.position = late;
                    self.clear_voices();
                    if let Some(t) = &self.timeline {
                        self.cursor = t.notes.partition_point(|n| (n.start as f64) < late);
                        for n in t.notes[..self.cursor]
                            .iter()
                            .filter(|n| (n.start + n.duration) as f64 > late)
                            .rev()
                            .take(VOICES)
                        {
                            #[cfg(feature = "pd")]
                            if self.backend == pd_runtime::Backend::Pd
                                && self
                                    .performance
                                    .as_ref()
                                    .is_none_or(|(p, g)| p.groups[*g].parts.contains(&n.part))
                            {
                                if let Some(pd) = &mut self.pd {
                                    pd.note(
                                        n.key,
                                        n.velocity,
                                        ((n.start + n.duration) as f64 - late).max(0.) as f32,
                                        n.program,
                                        n.channel,
                                    );
                                }
                            }
                            self.voices.push(Voice::new(*n, late, self.rate));
                        }
                    }
                }
                self.net_ack = Some((s.sequence, late * 1000.));
            }
        }
        let position = self.position;
        let mut sample = self.score_sample();
        if let (Some(turn), Some(timeline)) = (self.net_turn, &self.timeline) {
            let bar = timeline.bar_at(position);
            if bar % 2 != turn as usize {
                sample = 0.;
                self.stereo = [0.; 2];
            } else {
                // Short ramps keep the handoff click-free, including sustained notes.
                let begin = timeline.bar_starts[bar];
                let end = timeline
                    .bar_starts
                    .get(bar + 1)
                    .copied()
                    .unwrap_or(timeline.duration as f64);
                let gain = ((position - begin) / 0.003)
                    .min((end - position) / 0.003)
                    .clamp(0., 1.);
                sample *= gain as f32;
                for value in &mut self.stereo {
                    *value *= gain as f32;
                }
            }
        }
        if let (Some((plan, group)), Some(score)) = (&self.performance, &self.timeline) {
            let gain = plan.gain(*group, position, score);
            sample *= gain;
            for value in &mut self.stereo {
                *value *= gain;
            }
        }
        self.net_last_frame = Some(at);
        self.mix_cue(sample)
    }
}

#[cfg(test)]
mod tests {
    #[cfg(feature = "pd")]
    #[test]
    fn local_coin_cue_keeps_pd_transport_and_obeys_mute() {
        let mut e = super::Engine::default();
        e.load(crate::pd::MIDI_SONGS).unwrap();
        e.set_playing(true);
        for _ in 0..4800 {
            e.sample();
        }
        let before = e.position;
        let selected = e.selected;
        e.cue = Some(crate::cue::Cue::coin());
        for _ in 0..4800 {
            e.sample();
        }
        assert!((e.position - before - 0.1).abs() < 0.0001);
        assert_eq!(e.selected, selected);
        assert!(e.pd.is_some());
        e.set_playing(false);
        let paused = e.position;
        e.cue = Some(crate::cue::Cue::coin());
        let energy = (0..12000)
            .map(|_| {
                let v = e.sample();
                v * v
            })
            .sum::<f32>();
        assert!(
            energy > 0.01,
            "Connection cue must work while the shared score is paused"
        );
        assert_eq!(e.position, paused);
        e.muted = true;
        e.cue = Some(crate::cue::Cue::coin());
        for _ in 0..12000 {
            assert_eq!(e.sample(), 0.);
        }
    }
    #[cfg(all(feature = "pd", feature = "network"))]
    #[test]
    fn enabling_host_adopts_the_live_pd_engine_without_reset() {
        let mut e = super::Engine::default();
        e.load(crate::pd::MIDI_SONGS).unwrap();
        e.set_playing(true);
        for _ in 0..48000 {
            e.sample();
        }
        let before = e.position;
        let voices = e.voices.len();
        let shared = std::sync::Arc::new(std::sync::Mutex::new(e));
        let pointer = shared.lock().unwrap().pd.as_ref().unwrap() as *const _;
        let _host = crate::network::Handle::start(
            std::sync::Arc::downgrade(&shared),
            crate::network::Options {
                advertise: false,
                ..crate::network::Options::host()
            },
        );
        let e = shared.lock().unwrap();
        assert!(e.playing);
        assert_eq!(e.position, before);
        assert_eq!(e.voices.len(), voices);
        assert_eq!(
            e.pd.as_ref().unwrap() as *const _,
            pointer,
            "Hosting must keep the same live Pd engine"
        );
        let (sequence, index, target, playing) = e.net_join_state(2000.).unwrap();
        assert_eq!(sequence, 1);
        assert_eq!(index, crate::pd::MIDI_SONGS);
        assert!(playing);
        assert!((target - (before * 1000. + 2000.)).abs() < 1.);
    }
    #[cfg(all(feature = "pd", feature = "network"))]
    #[test]
    fn pd_transport_tracks_device_time_across_missed_buffers() {
        let mut e = super::Engine::default();
        let start = std::time::Instant::now();
        e.net_arm(1, Some(crate::pd::MIDI_SONGS), start, None)
            .unwrap();
        e.render_at(start);
        e.render_at(start + std::time::Duration::from_millis(250));
        assert!((e.position - 0.25 - 1. / e.rate).abs() < 0.0001);
        e.render_at(start + std::time::Duration::from_millis(240));
        assert!(
            (e.position - 0.24 - 1. / e.rate).abs() < 0.0001,
            "Signed callback jitter must not create a forward bias"
        );
        e.set_playing(false);
        let paused = e.position;
        e.set_playing(true);
        e.render_at(start + std::time::Duration::from_secs(10));
        assert!(
            (e.position - paused - 1. / e.rate).abs() < 0.0001,
            "Resume must retain its paused position"
        );
    }
    #[cfg(feature = "pd")]
    #[test]
    fn all_pd_songs_have_zero_preroll_meters_mute_and_automatic_routing() {
        use super::*;
        assert_eq!(embedded_songs().len(), 20);
        let mut e = Engine::default();
        for (i, song) in crate::pd::SONGS.iter().enumerate() {
            let index = crate::pd::MIDI_SONGS + i;
            let timeline = parse_midi(embedded_songs()[index].bytes).unwrap();
            assert!(
                timeline.notes[0].start < 0.005,
                "{} has a count-in",
                song.title
            );
            assert_eq!(timeline.parts.len(), 7);
            if song.id.contains("stage") {
                assert!(
                    timeline
                        .notes
                        .iter()
                        .filter(|note| note.channel == 6)
                        .all(|note| note.start > 0.005),
                    "{} starts with a crash",
                    song.title
                );
            }
            let entry = embedded_songs()[index];
            e.assign(
                crate::portable::AssignedSong::new(entry.filename, entry.source_bytes()).unwrap(),
            )
            .unwrap();
            assert!(e.pd.is_some());
            e.set_playing(true);
            let mut energy = 0f64;
            let mut stereo_difference = 0f64;
            for _ in 0..48000 {
                let v = e.sample();
                assert!(v.is_finite());
                energy += v as f64 * v as f64;
                stereo_difference += (e.stereo[0] - e.stereo[1]).abs() as f64;
            }
            assert!(
                energy > 0.01,
                "{} did not play at transport zero",
                song.title
            );
            assert!(
                stereo_difference > 0.1,
                "{} lost its stereo mix",
                song.title
            );
            let source = std::str::from_utf8(
                crate::pd::ASSETS
                    .iter()
                    .find(|a| a.name == song.patch)
                    .unwrap()
                    .bytes,
            )
            .unwrap();
            assert_eq!(source.matches(" vu 22 160 ").count(), 2);
            assert!(source.contains("empty empty Mute"));
            e.muted = true;
            for _ in 0..64 {
                assert_eq!(e.sample(), 0.);
                assert_eq!(e.stereo, [0.; 2]);
            }
            e.muted = false;
        }
        e.load(0).unwrap();
        assert!(
            e.pd.is_none(),
            "MIDI must automatically return to its original renderer"
        );
    }
    #[cfg(feature = "pd")]
    #[test]
    fn assigned_pd_files_play_relative_abstractions_pause_mute_and_return_to_midi() {
        use crate::portable::{AssignedSong, SongFormat};
        let directory = std::env::temp_dir().join(format!(
            "emidi-assigned-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&directory).unwrap();
        let entry = directory.join("standalone.PD");
        let voice = directory.join("assigned_voice.pd");
        std::fs::write(&entry,b"#N canvas 0 0 400 300 12;\n#X obj 20 20 assigned_voice;\n#X obj 20 80 dac~;\n#X connect 0 0 1 0;\n#X connect 0 0 1 1;\n").unwrap();
        std::fs::write(&voice,b"#N canvas 0 0 400 300 12;\n#X obj 20 20 osc~ 330;\n#X obj 20 50 *~ 0.2;\n#X obj 20 80 outlet~;\n#X connect 0 0 1 0;\n#X connect 1 0 2 0;\n").unwrap();
        let assigned = AssignedSong::from_file(&entry).unwrap();
        assert_eq!(assigned.format().unwrap(), SongFormat::PureData);
        let mut engine = super::Engine::default();
        engine.assign(assigned).unwrap();
        assert!(engine.pd.is_some());
        let mut energy = 0.;
        for _ in 0..4800 {
            let value = engine.sample();
            energy += value * value;
        }
        assert!(energy > 1.);
        engine.set_playing(false);
        let position = engine.position;
        for _ in 0..256 {
            assert_eq!(engine.sample(), 0.);
        }
        assert_eq!(engine.position, position);
        engine.set_playing(true);
        engine.muted = true;
        for _ in 0..256 {
            assert_eq!(engine.sample(), 0.);
            assert_eq!(engine.stereo, [0.; 2]);
        }
        assert!(engine.position > position);
        engine.muted = false;
        engine.volume = 0.;
        for _ in 0..256 {
            assert_eq!(engine.sample(), 0.);
        }
        engine.volume = 0.4;
        assert!((0..256).any(|_| engine.sample().abs() > 0.001));
        let midi = AssignedSong::new("again.MID", crate::portable::SONGS[0].bytes).unwrap();
        engine.assign(midi).unwrap();
        assert!(engine.pd.is_none());
        assert!((0..4800).any(|_| engine.sample().abs() > 0.001));
        let embedded = crate::portable::embedded_songs()
            .iter()
            .find(|song| song.format() == SongFormat::PureData)
            .unwrap();
        assert!(embedded.source_bytes().starts_with(b"#N canvas "));
        let bundled = AssignedSong::new(embedded.filename, embedded.source_bytes()).unwrap();
        assert!(bundled.timeline().unwrap().duration.is_finite());
        engine.assign(bundled).unwrap();
        assert!((0..48000).any(|_|engine.sample().abs()>0.001),"Assigning a bundled .pd file must retain its e_midi timeline and companion instruments");
        assert!(AssignedSong::new("bad.pd", b"not a Pd patch").is_err());
        assert!(AssignedSong::new("bad.ogg", b"x").is_err());
        std::fs::remove_file(entry).unwrap();
        std::fs::remove_file(voice).unwrap();
        std::fs::remove_dir(directory).unwrap();
    }
    #[cfg(feature = "pd")]
    #[test]
    fn embedded_assigned_companions_and_late_join_share_the_dsp_clock() {
        let index = crate::pd::file_index("sync-test/clocked-tone.pd").unwrap();
        let mut host = super::Engine::default();
        let mut guest = super::Engine::default();
        let start = Instant::now() + Duration::from_secs(1);
        host.net_arm(1, Some(index), start, None).unwrap();
        assert_eq!(host.render_at(start - Duration::from_millis(1)), 0.);
        let rate = host.rate as usize;
        let mut peak = 0f32;
        for i in 0..rate * 3 {
            peak = peak.max(
                host.render_at(start + Duration::from_secs_f64(i as f64 / host.rate))
                    .abs(),
            );
        }
        assert!(
            peak > 0.02,
            "Embedded sibling abstraction must consume the WAV"
        );
        guest
            .net_catch_up(
                1,
                index,
                start + Duration::from_secs(3),
                3000.,
                true,
                None,
                0,
                false,
            )
            .unwrap();
        for i in 0..rate / 10 {
            assert_eq!(
                guest.render_at(start + Duration::from_secs_f64(3. + i as f64 / guest.rate)),
                0.,
                "Silent DSP replay before catching up"
            );
        }
        for i in rate / 10..rate * 2 {
            guest.render_at(start + Duration::from_secs_f64(3. + i as f64 / guest.rate));
        }
        assert!(!guest.net_join_pending());
        assert!((guest.pd_elapsed as f64 / guest.rate - guest.position).abs() < 0.001);
        for i in rate * 3..rate * 5 {
            host.render_at(start + Duration::from_secs_f64(i as f64 / host.rate));
        }
        let mut energy = 0f64;
        let mut error = 0f64;
        for i in 0..rate / 2 {
            let at = start + Duration::from_secs_f64(5. + i as f64 / host.rate);
            let a = host.render_at(at);
            let b = guest.render_at(at);
            energy += (a as f64).powi(2);
            error += ((a - b) as f64).powi(2);
        }
        assert!(energy > 0.01);
        assert!(
            error / energy < 0.001,
            "Late join PCM diverged: {error}/{energy}"
        );
    }
    #[cfg(feature = "pd")]
    #[test]
    fn pd_song_is_selected_automatically_and_obeys_emidi_transport() {
        let mut e = super::Engine::default();
        e.load(crate::pd::MIDI_SONGS).unwrap();
        assert!(e.pd.is_some());
        e.set_playing(true);
        let mut energy = 0f64;
        for _ in 0..144000 {
            let v = e.sample();
            assert!(v.is_finite() && v.abs() <= 1.);
            energy += v as f64 * v as f64;
        }
        assert!(energy > 1., "e_midi timeline must drive actual Pd audio");
        assert!((e.position - 3.).abs() < 0.001);
        e.muted = true;
        for _ in 0..128 {
            assert_eq!(e.sample(), 0.);
        }
        e.muted = false;
        e.volume = 0.;
        for _ in 0..128 {
            assert_eq!(e.sample(), 0.);
        }
        e.set_playing(false);
        let position = e.position;
        assert_eq!(e.sample(), 0.);
        assert_eq!(e.position, position);
        e.clear_voices();
        assert!(e.voices.is_empty());
    }

    use super::*;
    #[cfg(feature = "network")]
    #[test]
    fn follower_drift_changes_transport_continuously_and_resets_on_control() {
        let at = Instant::now();
        let mut e = Engine::default();
        e.timeline = Some(Timeline {
            notes: vec![PlaybackNote {
                start: 0.,
                duration: 8.,
                channel: 0,
                key: 69,
                velocity: 100,
                program: 32,
                part: 0,
            }],
            parts: vec![],
            duration: 10.,
            bar_starts: vec![0., 2., 4., 6., 8.],
        });
        e.set_playing(true);
        e.net_sequence = 7;
        let mut previous = 0.;
        for n in 0..240_000 {
            if n % 24_000 == 0 {
                e.net_observe_drift(7, 30., true);
            }
            e.render_at(at + Duration::from_secs_f64(n as f64 / 48_000.));
            // Instant quantizes each device timestamp to nanoseconds.
            let step = e.position - previous;
            assert!((0.998 / 48_000. - 1e-9..1.002 / 48_000. + 1e-9).contains(&step));
            previous = e.position;
        }
        assert!(e.position < 4.998 && e.position > 4.98);
        assert_eq!(e.voices.len(), 1, "A sustained voice must not restart");
        assert_eq!(e.voices[0].step, 440. / 48_000., "Pitch stays at A440");
        e.net_arm(8, None, at + Duration::from_secs(6), None)
            .unwrap();
        assert_eq!(e.drift_slew.factor(), 1.);
        assert!(e.scheduled.is_some());
        e.net_cancel();
        assert_eq!(e.drift_slew.factor(), 1.);
    }
    #[cfg(feature = "network")]
    #[test]
    fn late_join_restores_sustained_notes_at_the_target_position() {
        let at = Instant::now() + Duration::from_secs(2);
        let mut e = Engine::default();
        e.net_catch_up(7, 0, at, 10_000., true, None, 1, false)
            .unwrap();
        e.timeline = Some(Timeline {
            notes: vec![
                PlaybackNote {
                    start: 0.,
                    duration: 2.,
                    channel: 0,
                    key: 40,
                    velocity: 100,
                    program: 32,
                    part: 1,
                },
                PlaybackNote {
                    start: 1.,
                    duration: 20.,
                    channel: 0,
                    key: 69,
                    velocity: 100,
                    program: 32,
                    part: 1,
                },
                PlaybackNote {
                    start: 11.,
                    duration: 1.,
                    channel: 0,
                    key: 72,
                    velocity: 100,
                    program: 32,
                    part: 1,
                },
            ],
            parts: vec![],
            duration: 22.,
            bar_starts: vec![0., 4., 8., 12., 16., 20.],
        });
        assert_eq!(e.render_at(at - Duration::from_millis(1)), 0.);
        assert!(e.voices.is_empty());
        e.render_at(at + Duration::from_millis(5));
        assert!((e.position - 10.005).abs() < 0.001);
        assert_eq!(e.voices.len(), 1);
        assert_eq!(e.voices[0].note.key, 69);
        assert_eq!(
            e.cursor, 2,
            "old completed notes are skipped and future notes retained"
        );
        assert_eq!(e.net_sequence, 7);
    }
    #[cfg(feature = "network")]
    #[test]
    fn paused_snapshots_and_pause_during_catchup_remain_silent() {
        let at = Instant::now() + Duration::from_secs(2);
        let mut e = Engine::default();
        e.net_catch_up(2, 0, at, 8_000., false, None, 1, false)
            .unwrap();
        assert_eq!(e.render_at(at - Duration::from_millis(100)), 0.);
        assert_eq!(e.render_at(at), 0.);
        assert_eq!(e.position, 8.);
        assert!(!e.playing);
        e.net_catch_up(3, 0, at, 10_000., true, None, 1, false)
            .unwrap();
        e.net_arm(4, None, at + Duration::from_secs(1), None)
            .unwrap();
        assert_eq!(e.render_at(at - Duration::from_millis(1)), 0.);
        assert_eq!(e.render_at(at + Duration::from_millis(500)), 0.);
        e.render_at(at + Duration::from_secs(1));
        assert_eq!(e.position, 11.);
        assert!(!e.playing);
    }
    #[cfg(feature = "network")]
    #[test]
    fn catchup_enters_the_current_score_group_cue() {
        let score = parse_midi(embedded_songs()[0].bytes).unwrap();
        let plan = crate::arrangement::Arrangement::call_response(&score, [1, 2], 4).unwrap();
        let position = score.bar_starts[5] + 0.1;
        let at = Instant::now();
        let mut e = Engine::default();
        e.net_catch_up(9, 0, at, position * 1000., true, Some(plan), 1, false)
            .unwrap();
        e.render_at(at);
        assert_eq!(e.net_cue().as_deref(), Some("B response"));
        assert_eq!(e.net_group(), Some(1));
        assert!(e.net_bar_state().1, "group B is enabled in its current cue");
    }
    #[cfg(feature = "network")]
    #[test]
    fn joined_play_button_requests_host_instead_of_starting_locally() {
        use crate::network::{Handle, Options};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let mut host = Player::default();
        host.network = Some(Handle::start(
            Arc::downgrade(&host.state),
            Options {
                port,
                advertise: false,
                ..Options::host()
            },
        ));
        let mut guest = Player::default();
        guest.network = Some(Handle::start(
            Arc::downgrade(&guest.state),
            Options::join(Some(format!("tcp/127.0.0.1:{port}"))),
        ));
        let wait = |condition: &dyn Fn() -> bool| {
            let start = Instant::now();
            while !condition() && start.elapsed() < Duration::from_secs(10) {
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(condition());
        };
        wait(&|| host.network_status().ready == 1 && guest.network_status().ready == 1);
        assert!(
            !guest.state.lock().unwrap().playing,
            "clock readiness must not start audio"
        );
        guest.toggle();
        wait(&|| host.network_status().sequence == 1 && guest.network_status().sequence == 1);
        let (host_at, guest_at) = {
            let a = host.state.lock().unwrap();
            let b = guest.state.lock().unwrap();
            assert_eq!(a.net_sequence, b.net_sequence);
            (
                a.scheduled.as_ref().unwrap().at,
                b.scheduled.as_ref().unwrap().at,
            )
        };
        assert!(
            host_at.max(guest_at).duration_since(host_at.min(guest_at))
                < Duration::from_millis(100)
        );
        std::thread::sleep(Duration::from_millis(800));
        guest.toggle(); // Requests the shared pause; does not silently pause one engine.
        wait(&|| host.network_status().sequence == 2 && guest.network_status().sequence == 2);
        assert!(host.state.lock().unwrap().scheduled.as_ref().unwrap().pause);
        assert!(
            guest
                .state
                .lock()
                .unwrap()
                .scheduled
                .as_ref()
                .unwrap()
                .pause
        );
    }
    #[cfg(feature = "network")]
    #[test]
    fn ui_polling_and_network_telemetry_remain_responsive_under_audio_contention() {
        let (done, finished) = mpsc::channel();
        std::thread::spawn(move || {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            drop(listener);
            let mut player = Player::default();
            player.state.lock().unwrap().load(0).unwrap();
            player.network = Some(crate::network::Handle::start(
                Arc::downgrade(&player.state),
                crate::network::Options {
                    port,
                    advertise: false,
                    ..crate::network::Options::host()
                },
            ));
            let audio = player.state.clone();
            let running = Arc::new(std::sync::atomic::AtomicBool::new(true));
            let active = running.clone();
            let renderer = std::thread::spawn(move || {
                while active.load(std::sync::atomic::Ordering::Relaxed) {
                    let mut e = audio.lock().unwrap();
                    for _ in 0..64 {
                        e.sample();
                    }
                    drop(e);
                    std::thread::yield_now();
                }
            });
            let start = Instant::now();
            let mut polls = 0;
            while start.elapsed() < Duration::from_secs(2) {
                player.refresh();
                polls += 1;
                std::thread::sleep(Duration::from_micros(100));
            }
            running.store(false, std::sync::atomic::Ordering::Relaxed);
            renderer.join().unwrap();
            drop(player);
            done.send(polls).unwrap();
        });
        assert!(
            finished
                .recv_timeout(Duration::from_secs(8))
                .expect("UI/audio/network locks deadlocked")
                > 100
        );
    }
    #[test]
    fn octave_identity_changes_frequency_without_changing_score_time() {
        let render = |ratio| {
            let note = PlaybackNote {
                start: 0.,
                duration: 1.,
                channel: 0,
                key: 69,
                velocity: 100,
                program: 32,
                part: 1,
            };
            let mut engine = Engine {
                playing: true,
                pitch_ratio: ratio,
                timeline: Some(Timeline {
                    notes: vec![note],
                    parts: vec![],
                    duration: 1.,
                    bar_starts: vec![0.],
                }),
                ..Default::default()
            };
            let mut crossings = 0;
            let mut last = 0.;
            for _ in 0..4800 {
                let sample = engine.sample();
                if last <= 0. && sample > 0. {
                    crossings += 1;
                }
                last = sample;
            }
            (crossings, engine.position)
        };
        let (base, time) = render(1.);
        let (upper, upper_time) = render(2.);
        let (lower, lower_time) = render(0.5);
        assert!((base as i32 - 44).abs() <= 1);
        assert!((upper as i32 - 88).abs() <= 1);
        assert!((lower as i32 - 22).abs() <= 1);
        assert_eq!(time, upper_time);
        assert_eq!(time, lower_time);
    }
    #[cfg(feature = "network")]
    #[test]
    fn group_pcm_filters_parts_and_performs_together_without_losing_sustain() {
        use crate::{
            arrangement::{Arrangement, Cue, Group},
            portable::MusicalPart,
        };
        let score = Timeline {
            notes: vec![
                PlaybackNote {
                    start: 0.,
                    duration: 1.,
                    channel: 0,
                    key: 60,
                    velocity: 100,
                    program: 0,
                    part: 1,
                },
                PlaybackNote {
                    start: 0.,
                    duration: 1.,
                    channel: 1,
                    key: 40,
                    velocity: 100,
                    program: 0,
                    part: 2,
                },
            ],
            parts: vec![
                MusicalPart {
                    id: 1,
                    name: "up:".into(),
                    channels: vec![0],
                    programs: vec![0],
                    note_count: 1,
                    key_range: (60, 60),
                },
                MusicalPart {
                    id: 2,
                    name: "down:".into(),
                    channels: vec![1],
                    programs: vec![0],
                    note_count: 1,
                    key_range: (40, 40),
                },
            ],
            duration: 1.,
            bar_starts: vec![0., 0.1, 0.2, 0.3, 0.4, 0.5],
        };
        let plan = Arrangement {
            groups: vec![
                Group {
                    name: "A".into(),
                    parts: vec![1],
                },
                Group {
                    name: "B".into(),
                    parts: vec![2],
                },
            ],
            cues: vec![
                Cue {
                    name: "A".into(),
                    bars: 1,
                    groups: vec![0],
                },
                Cue {
                    name: "B".into(),
                    bars: 1,
                    groups: vec![1],
                },
                Cue {
                    name: "Both".into(),
                    bars: 1,
                    groups: vec![0, 1],
                },
            ],
        };
        plan.validate(&score).unwrap();
        let make = |g| Engine {
            timeline: Some(score.clone()),
            performance: Some((plan.clone(), g)),
            rate: 1000.,
            playing: true,
            ..Default::default()
        };
        let (mut a, mut b) = (make(0), make(1));
        let mut reference = Engine {
            timeline: Some(score.clone()),
            rate: 1000.,
            playing: true,
            ..Default::default()
        };
        reference
            .timeline
            .as_mut()
            .unwrap()
            .notes
            .retain(|n| n.part == 1);
        let mut energy = [[0f32; 2]; 3];
        let start = Instant::now();
        for i in 0..290 {
            let pos = a.position;
            let bar = score.bar_at(pos);
            let t = start + Duration::from_millis(i);
            let x = a.render_at(t);
            let y = b.render_at(t);
            let upper = reference.render_at(t);
            if bar == 0 {
                assert_eq!(y, 0.);
                if pos > 0.004 && pos < 0.096 {
                    assert!((x - upper).abs() < 1e-6);
                }
            }
            if bar == 1 {
                assert_eq!(x, 0.);
            }
            energy[bar][0] += x.abs();
            energy[bar][1] += y.abs();
        }
        assert!(energy[0][0] > 0.1 && energy[1][1] > 0.1);
        assert!(
            energy[2][0] > 0.1 && energy[2][1] > 0.1,
            "both parts must remain audible in the ensemble cue: {energy:?}"
        );
    }
    #[cfg(feature = "network")]
    #[test]
    fn alternating_pcm_hands_sustained_notes_to_the_other_player() {
        let make = |turn| Engine {
            timeline: Some(Timeline {
                notes: vec![PlaybackNote {
                    start: 0.,
                    duration: 1.,
                    channel: 0,
                    key: 60,
                    velocity: 100,
                    program: 0,
                    part: 0,
                }],
                parts: vec![],
                duration: 1.,
                bar_starts: vec![0., 0.1, 0.3, 0.5],
            }),
            net_turn: Some(turn),
            rate: 1000.,
            playing: true,
            ..Default::default()
        };
        let (mut host, mut phone) = (make(0), make(1));
        let mut energy = [0f32; 3];
        let start = Instant::now();
        for i in 0..490 {
            let pos = host.position;
            let a = host.render_at(start + Duration::from_millis(i));
            let b = phone.render_at(start + Duration::from_millis(i));
            let bar = if pos < 0.1 {
                0
            } else if pos < 0.3 {
                1
            } else {
                2
            };
            if bar % 2 == 0 {
                assert_eq!(b, 0.);
            } else {
                assert_eq!(a, 0.);
            }
            energy[bar] += a.abs() + b.abs();
        }
        assert!(
            energy.iter().all(|e| *e > 0.1),
            "sustained note must survive handoff: {energy:?}"
        );
    }
    #[test]
    fn synthesizer_is_bounded_and_transport_preserves_position() {
        let mut e = Engine::default();
        e.load(0).unwrap();
        e.playing = true;
        let mut energy = 0.;
        for _ in 0..96_000 {
            let value = e.sample();
            assert!(value.is_finite() && value.abs() <= 1.);
            energy += value.abs();
            assert!(e.voices.len() <= VOICES);
        }
        assert!(energy > 1.);
        let position = e.position;
        e.playing = false;
        assert_eq!(e.sample(), 0.);
        assert_eq!(e.position, position);
        e.playing = true;
        e.muted = true;
        assert_eq!(e.sample(), 0.);
        assert!(e.position > position);
        e.load(1).unwrap();
        assert_eq!(e.position, 0.);
        assert!(!e.playing);
        assert!(e.voices.is_empty());
    }
}
