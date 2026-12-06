//! Browser player backed by the portable e_midi catalog/timeline and Web Audio.
use crate::portable::{embedded_songs, parse_midi};
use wasm_bindgen::prelude::*;

#[wasm_bindgen(module = "/src/browser_audio.js")]
extern "C" {
    #[wasm_bindgen(js_name = loadSong)]
    fn load_song(notes: &js_sys::Float32Array, duration: f32);
    #[wasm_bindgen(js_name = togglePlayback)]
    fn toggle_playback();
    #[wasm_bindgen(js_name = setMuted)]
    fn set_muted(muted: bool);
    #[wasm_bindgen(js_name = setVolume)]
    fn set_volume(volume: f32);
    #[wasm_bindgen(js_name = readState)]
    fn read_state() -> js_sys::Array;
}

/// Audio is created lazily, only after toggle() is called from a user gesture.
pub struct Player {
    pub selected: usize,
    pub playing: bool,
    pub muted: bool,
    pub volume: u8,
    pub status: String,
    loaded: bool,
    checked_ms: f64,
}
impl Default for Player {
    fn default() -> Self {
        Self {
            selected: 0,
            playing: false,
            muted: false,
            volume: 40,
            status: String::new(),
            loaded: false,
            checked_ms: 0.,
        }
    }
}
impl Player {
    pub fn select(&mut self, index: usize) {
        self.selected = index.min(embedded_songs().len() - 1);
        self.loaded = false;
        self.prepare();
        self.playing = false;
    }
    fn prepare(&mut self) {
        match parse_midi(embedded_songs()[self.selected].bytes) {
            Ok(timeline) => {
                let mut data = Vec::with_capacity(timeline.notes.len() * 6);
                for n in timeline.notes {
                    data.extend_from_slice(&[
                        n.start,
                        n.duration,
                        n.channel as f32,
                        n.key as f32,
                        n.velocity as f32,
                        n.program as f32,
                    ]);
                }
                load_song(
                    &js_sys::Float32Array::from(data.as_slice()),
                    timeline.duration,
                );
                self.loaded = true;
                self.status.clear();
            }
            Err(e) => self.status = format!("Music: {e}"),
        }
    }
    pub fn toggle(&mut self) {
        if !self.loaded {
            self.prepare();
        }
        if self.loaded {
            toggle_playback();
            self.checked_ms = 0.;
            self.poll();
        }
    }
    pub fn mute(&mut self) {
        self.muted = !self.muted;
        set_muted(self.muted);
    }
    pub fn change_volume(&mut self, delta: i16) {
        self.volume = (self.volume as i16 + delta).clamp(0, 100) as u8;
        set_volume(self.volume as f32 / 100.);
    }
    /// Poll at most 2.5 times/second; returns whether a UI update is needed.
    pub fn poll(&mut self) -> bool {
        let now = js_sys::Date::now();
        if !self.loaded || now - self.checked_ms < 400. {
            return false;
        }
        self.checked_ms = now;
        let state = read_state();
        let playing = state.get(0).as_bool().unwrap_or(false);
        let status = state.get(1).as_string().unwrap_or_default();
        let changed = self.playing != playing || self.status != status;
        self.playing = playing;
        self.status = status;
        changed
    }
}
