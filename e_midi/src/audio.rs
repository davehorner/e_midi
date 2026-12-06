//! Bounded PCM synthesis for desktop and Android, without a MIDI output device.
use crate::portable::{embedded_songs, parse_midi, PlaybackNote, Timeline};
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
pub(crate) struct Engine {
    timeline: Option<Timeline>,
    voices: Vec<Voice>,
    cursor: usize,
    position: f64,
    rate: f64,
    playing: bool,
    muted: bool,
    volume: f32,
    selected: usize,
    error: Option<String>,
    #[cfg(feature = "audio-ipc")]
    events: Option<mpsc::SyncSender<e_midi_shared::ipc::Event>>,
    #[cfg(feature = "audio-ipc")]
    ipc_status: String,
}
impl Default for Engine {
    fn default() -> Self {
        Self {
            timeline: None,
            voices: Vec::with_capacity(VOICES),
            cursor: 0,
            position: 0.,
            rate: 48_000.,
            playing: false,
            muted: false,
            volume: 0.4,
            selected: 0,
            error: None,
            #[cfg(feature = "audio-ipc")]
            events: None,
            #[cfg(feature = "audio-ipc")]
            ipc_status: String::new(),
        }
    }
}
impl Engine {
    fn set_playing(&mut self, playing: bool) {
        #[cfg(feature = "audio-ipc")]
        if self.playing != playing {
            for voice in self.voices.iter().filter(|v| !v.released) {
                emit(&self.events, &voice.note, playing);
            }
        }
        self.playing = playing;
    }
    fn load(&mut self, index: usize) -> anyhow::Result<()> {
        let timeline = parse_midi(embedded_songs()[index].bytes)?;
        self.timeline = Some(timeline);
        self.selected = index;
        self.reset();
        self.playing = false;
        self.error = None;
        Ok(())
    }
    fn reset(&mut self) {
        self.position = 0.;
        self.cursor = 0;
        self.clear_voices();
    }
    fn clear_voices(&mut self) {
        #[cfg(feature = "audio-ipc")]
        for voice in &self.voices {
            emit(&self.events, &voice.note, false);
        }
        self.voices.clear();
    }
    fn sample(&mut self) -> f32 {
        if !self.playing {
            return 0.;
        }
        let Some(timeline) = &self.timeline else {
            return 0.;
        };
        if self.position >= timeline.duration as f64 {
            self.playing = false;
            self.clear_voices();
            return 0.;
        }
        while self.cursor < timeline.notes.len()
            && timeline.notes[self.cursor].start as f64 <= self.position
        {
            let n = &timeline.notes[self.cursor];
            if self.voices.len() == VOICES {
                #[cfg(feature = "audio-ipc")]
                emit(&self.events, &self.voices[0].note, false);
                self.voices.remove(0);
            }
            #[cfg(feature = "audio-ipc")]
            emit(&self.events, n, true);
            self.voices.push(Voice {
                note: *n,
                phase: 0.,
                began: self.position,
                step: 440. * 2f32.powf((n.key as f32 - 69.) / 12.) / self.rate as f32,
                amplitude: 0.07 * (n.velocity as f32 / 127.).powf(1.5),
                released: false,
            });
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
            sum += wave * attack * decay * release * v.amplitude;
            v.phase = (v.phase + v.step).fract();
            true
        });
        self.position += 1. / self.rate;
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
        }
    }
}
impl Player {
    pub fn pause_handle(&self) -> PauseHandle {
        PauseHandle(Arc::downgrade(&self.state))
    }
    /// Connect to the legacy e_midi JSON event bus (iceoryx2 0.7).
    #[cfg(feature = "audio-ipc")]
    pub fn enable_ipc(&mut self) {
        self.enable_ipc_named("e_midi_events");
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
        let index = index.min(embedded_songs().len() - 1);
        let result = self.state.lock().unwrap().load(index);
        if let Err(e) = result {
            self.state.lock().unwrap().error = Some(e.to_string());
        }
        self.refresh();
    }
    pub fn toggle(&mut self) {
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
        if self.checked.elapsed() < Duration::from_millis(400) {
            return false;
        }
        self.checked = Instant::now();
        self.refresh()
    }
    fn refresh(&mut self) -> bool {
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
        let changed = self.playing != state.playing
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
    let s = seconds as u64;
    format!("{}:{:02}", s / 60, s % 60)
}
fn output(state: Arc<Mutex<Engine>>, rx: mpsc::Receiver<()>) -> anyhow::Result<()> {
    while !state.lock().unwrap().playing {
        if matches!(
            rx.recv_timeout(Duration::from_millis(40)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ) {
            return Ok(());
        }
    }
    let device = cpal::default_host()
        .default_output_device()
        .ok_or_else(|| anyhow::anyhow!("No audio output device"))?;
    let supported = device.default_output_config()?;
    let config: cpal::StreamConfig = supported.clone().into();
    state.lock().unwrap().rate = config.sample_rate.0 as f64;
    let stream = match supported.sample_format() {
        cpal::SampleFormat::F32 => stream::<f32>(&device, &config, state.clone())?,
        cpal::SampleFormat::I16 => stream::<i16>(&device, &config, state.clone())?,
        cpal::SampleFormat::U16 => stream::<u16>(&device, &config, state.clone())?,
        other => anyhow::bail!("Unsupported audio sample format {other:?}"),
    };
    let mut running = false;
    loop {
        let playing = state.lock().unwrap().playing;
        if playing != running {
            if playing {
                stream.play()?;
            } else {
                stream.pause()?;
            }
            running = playing;
        }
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
                if song_index >= embedded_songs().len() {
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
                    song_name: embedded_songs()[self.selected].title.into(),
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
                current_song_name: embedded_songs()[self.selected].title.into(),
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
) -> Result<cpal::Stream, cpal::BuildStreamError> {
    let channels = config.channels as usize;
    let errors = state.clone();
    device.build_output_stream(
        config,
        move |data: &mut [T], _| {
            let mut engine = state.lock().unwrap();
            for frame in data.chunks_mut(channels) {
                let value = T::from_sample(engine.sample());
                frame.fill(value);
            }
        },
        move |error| {
            let mut state = errors.lock().unwrap();
            state.playing = false;
            state.error = Some(error.to_string());
        },
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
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
