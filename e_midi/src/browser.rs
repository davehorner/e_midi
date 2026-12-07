//! Browser player backed by the portable e_midi catalog/timeline and Web Audio.
#[cfg(feature = "web-network")]
pub use crate::browser_session::Status as NetworkStatus;
use crate::portable::{embedded_songs, parse_midi};
use wasm_bindgen::prelude::*;

#[wasm_bindgen(module = "/src/browser_audio.js")]
extern "C" {
    #[wasm_bindgen(js_name = setTranspose)]
    fn set_transpose(value: i8);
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
    #[cfg(feature = "web-network")]
    #[wasm_bindgen(js_name=enableNetworkAudio)]
    fn enable_audio() -> String;
    #[cfg(feature = "web-network")]
    #[wasm_bindgen(js_name=chooseNetworkEndpoint)]
    fn choose_endpoint(edit: bool) -> String;
}

/// Audio is created lazily, only after toggle() is called from a user gesture.
pub struct Player {
    transpose: i8,
    group_selections: [usize; 2],
    group_bars: u16,
    network_sequence: u64,
    pub selected: usize,
    pub playing: bool,
    pub muted: bool,
    pub volume: u8,
    pub status: String,
    loaded: bool,
    checked_ms: f64,
    #[cfg(feature = "web-network")]
    network: Option<crate::browser_session::Client>,
    #[cfg(feature = "web-network")]
    network_group: u8,
}
impl Default for Player {
    fn default() -> Self {
        Self {
            transpose: 0,
            group_selections: [0, 0],
            group_bars: 4,
            network_sequence: 0,
            selected: 0,
            playing: false,
            muted: false,
            volume: 40,
            status: String::new(),
            loaded: false,
            checked_ms: 0.,
            #[cfg(feature = "web-network")]
            network: None,
            #[cfg(feature = "web-network")]
            network_group: 1,
        }
    }
}
impl Player {
    #[cfg(feature = "web-network")]
    fn request_transport(&mut self, command: crate::session::TransportRequest) {
        if let Some(n) = &self.network {
            n.request(command);
        }
        self.checked_ms = 0.;
    }
    #[cfg(feature = "web-network")]
    pub fn play_together(&mut self) {
        self.request_transport(crate::session::TransportRequest::Play {
            index: self.selected,
        });
    }
    #[cfg(feature = "web-network")]
    pub fn trade_bars(&mut self) {
        self.request_transport(crate::session::TransportRequest::TradeBars {
            index: self.selected,
        });
    }
    #[cfg(feature = "web-network")]
    pub fn pause_together(&mut self) {
        self.request_transport(crate::session::TransportRequest::Pause);
    }
    #[cfg(feature = "web-network")]
    pub fn play_groups(&mut self) {
        self.request_transport(crate::session::TransportRequest::Perform {
            index: self.selected,
            parts: self.group_selections,
            bars: self.group_bars,
        });
    }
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
    pub fn cycle_group_part(&mut self, group: usize) {
        if group < 2 {
            self.group_selections[group] = (self.group_selections[group] + 1)
                % (crate::portable::song_parts(self.selected).len() + 1);
        }
    }
    pub fn cycle_group_bars(&mut self) {
        self.group_bars = match self.group_bars {
            1 => 2,
            2 => 4,
            4 => 8,
            _ => 1,
        };
    }
    pub fn transpose(&self) -> i8 {
        self.transpose
    }
    pub fn cycle_transpose(&mut self) {
        self.transpose = match self.transpose {
            0 => 12,
            12 => -12,
            _ => 0,
        };
        set_transpose(self.transpose);
    }
    #[cfg(feature = "web-network")]
    pub fn join_groups(&mut self) {
        // A host restart rotates its token; do not silently reuse the stale URL.
        let disconnected = self.network.as_ref().is_some_and(|n| !n.status().active);
        self.join_groups_with_prompt(disconnected);
    }
    #[cfg(feature = "web-network")]
    pub fn change_connection(&mut self) {
        self.join_groups_with_prompt(true);
    }
    #[cfg(feature = "web-network")]
    fn join_groups_with_prompt(&mut self, edit: bool) {
        let endpoint = choose_endpoint(edit);
        if endpoint.is_empty() {
            return;
        }
        self.leave_network();
        self.network_sequence = 0;
        let error = enable_audio();
        if !error.is_empty() {
            self.status = error;
            return;
        }
        match crate::browser_session::Client::connect(&endpoint, self.network_group) {
            Ok(n) => self.network = Some(n),
            Err(_) => {
                self.status = "Could not open WebSocket; use the native browser join link".into()
            }
        }
        self.checked_ms = 0.;
    }
    #[cfg(feature = "web-network")]
    pub fn network_status(&self) -> crate::browser_session::Status {
        self.network.as_ref().map_or_else(
            || crate::browser_session::Status {
                my_group: self.network_group,
                ..Default::default()
            },
            |n| n.status(),
        )
    }
    #[cfg(feature = "web-network")]
    pub fn leave_network(&mut self) {
        self.network = None;
        self.loaded = false;
        self.playing = false;
    }
    #[cfg(feature = "web-network")]
    pub fn set_group(&mut self, group: u8) {
        if group < 8 {
            self.network_group = group;
            if let Some(n) = &self.network {
                n.set_group(group);
            }
        }
    }
    pub fn select(&mut self, index: usize) {
        #[cfg(feature = "web-network")]
        if self.network.as_ref().is_some_and(|n| n.status().active) {
            self.selected = index.min(embedded_songs().len() - 1);
            self.group_selections = [0, 0];
            return;
        }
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
        #[cfg(feature = "web-network")]
        if self.network.as_ref().is_some_and(|n| n.status().active) {
            if self.playing {
                self.pause_together();
            } else {
                self.play_together();
            }
            return;
        }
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
        if now - self.checked_ms < 400. {
            return false;
        }
        self.checked_ms = now;
        #[allow(unused_mut)]
        let mut network_message = String::new();
        #[cfg(feature = "web-network")]
        if let Some(n) = &mut self.network {
            let status = n.poll();
            if status.sequence > self.network_sequence {
                self.selected = status.selected;
                self.network_sequence = status.sequence;
            }
            network_message = format!(
                " · {} · group {} · bar {} {}",
                status.message,
                (b'A' + status.my_group) as char,
                status.bar + 1,
                status.turn
            );
            network_message.push_str(&format!(" · {}", status.request_message));
            self.loaded = true;
        }
        if !self.loaded {
            return false;
        }
        let state = read_state();
        let playing = state.get(0).as_bool().unwrap_or(false);
        let status = state.get(1).as_string().unwrap_or_default() + &network_message;
        let changed = self.playing != playing || self.status != status;
        self.playing = playing;
        self.status = status;
        changed
    }
}
