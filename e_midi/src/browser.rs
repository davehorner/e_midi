//! Browser player backed by the portable e_midi catalog/timeline and Web Audio.
#[cfg(feature = "web-network")]
pub use crate::browser_session::Status as NetworkStatus;
use crate::portable::{embedded_songs, parse_midi};
use wasm_bindgen::prelude::*;

#[wasm_bindgen(module = "/src/browser_audio.js")]
extern "C" {
    #[wasm_bindgen(js_name=playCue)]
    fn play_cue(notes: &js_sys::Float32Array);
    #[cfg(feature = "pd")]
    #[wasm_bindgen(js_name=configurePdSong)]
    fn configure_pd_song_js(id: &str, asset_hash: &str, catalog: &JsValue);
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
    #[wasm_bindgen(js_name=readLevels)]
    fn read_levels() -> js_sys::Array;
    #[cfg(feature = "web-network")]
    #[wasm_bindgen(js_name=enableNetworkAudio)]
    fn enable_audio() -> String;
    #[cfg(feature = "web-network")]
    #[wasm_bindgen(js_name=chooseNetworkEndpoint)]
    fn choose_endpoint(edit: bool) -> String;
}

#[cfg(feature = "pd")]
thread_local! {
    // Construct lazily on first Pd selection, just as MIDI notes are copied to JS.
    static PD_CATALOG:JsValue={
        fn field(object:&js_sys::Object,key:&str,value:&JsValue){js_sys::Reflect::set(object,&JsValue::from_str(key),value).unwrap();}
        let catalog=js_sys::Object::new();
        field(&catalog,"assetHash",&JsValue::from_str(crate::pd::ASSET_HASH));
        field(&catalog,"midiPatch",&JsValue::from_str(pd_runtime::MIDI_PATCH));
        field(&catalog,"voicePatch",&JsValue::from_str(pd_runtime::MIDI_VOICE));
        let songs=js_sys::Array::new();
        for song in crate::pd::SONGS{
            let value=js_sys::Object::new();field(&value,"id",&song.id.into());field(&value,"patch",&song.patch.into());songs.push(&value);
        }
        let files=js_sys::Array::new();
        for asset in crate::pd::ASSETS{
            let value=js_sys::Object::new();field(&value,"name",&asset.name.into());
            if asset.name.ends_with(".pd")||asset.name.ends_with(".txt"){field(&value,"text",&JsValue::from_str(std::str::from_utf8(asset.bytes).expect("Embedded Pd text is UTF-8")));}
            else{field(&value,"bytes",&js_sys::Uint8Array::from(asset.bytes));}files.push(&value);
        }
        field(&catalog,"songs",&songs);field(&catalog,"files",&files);catalog.into()
    };
    static ASSIGNED_ID:std::cell::Cell<u64>=const{std::cell::Cell::new(0)};
}
#[cfg(feature = "pd")]
pub(crate) fn configure_pd_song(id: &str, asset_hash: &str) {
    if id.is_empty() {
        configure_pd_song_js(id, asset_hash, &JsValue::NULL);
    } else {
        PD_CATALOG.with(|catalog| configure_pd_song_js(id, asset_hash, catalog));
    }
}
#[cfg(feature = "pd")]
fn configure_assigned_pd_identity(
    song: &crate::portable::AssignedSong,
    id: &str,
    hash: &str,
) -> anyhow::Result<()> {
    fn field(object: &js_sys::Object, key: &str, value: &JsValue) {
        js_sys::Reflect::set(object, &key.into(), value).unwrap();
    }
    let catalog = js_sys::Object::new();
    field(&catalog, "assetHash", &hash.into());
    field(&catalog, "midiPatch", &pd_runtime::MIDI_PATCH.into());
    field(&catalog, "voicePatch", &pd_runtime::MIDI_VOICE.into());
    let entry = js_sys::Object::new();
    field(&entry, "id", &id.into());
    field(&entry, "patch", &song.filename.as_str().into());
    field(
        &entry,
        "autonomous",
        &(!song.timeline()?.duration.is_finite()).into(),
    );
    let songs = js_sys::Array::new();
    songs.push(&entry);
    field(&catalog, "songs", &songs);
    let files = js_sys::Array::new();
    let patch = js_sys::Object::new();
    field(&patch, "name", &song.filename.as_str().into());
    field(&patch, "text", &std::str::from_utf8(&song.bytes)?.into());
    files.push(&patch);
    if crate::pd::embedded_assignment_index(song).is_some() {
        for asset in crate::pd::ASSETS {
            let file = js_sys::Object::new();
            field(&file, "name", &asset.name.into());
            field(&file, "bytes", &js_sys::Uint8Array::from(asset.bytes));
            files.push(&file);
        }
    }
    for (name, bytes) in &song.assets {
        let file = js_sys::Object::new();
        field(&file, "name", &name.as_str().into());
        field(&file, "bytes", &js_sys::Uint8Array::from(bytes.as_slice()));
        files.push(&file);
    }
    field(&catalog, "files", &files);
    configure_pd_song_js(id, hash, &catalog);
    Ok(())
}
#[cfg(feature = "pd")]
fn configure_assigned_pd(song: &crate::portable::AssignedSong) -> anyhow::Result<()> {
    let hash = ASSIGNED_ID.with(|value| {
        let next = value.get() + 1;
        value.set(next);
        format!("assigned-{next}")
    });
    configure_assigned_pd_identity(song, "assigned-pd", &hash)
}
#[cfg(all(feature = "pd", feature = "web-network"))]
pub(crate) fn configure_network_song(index: usize) -> anyhow::Result<()> {
    if let Some(song) = crate::pd::assigned_file(index) {
        return configure_assigned_pd_identity(
            &song,
            &format!("embedded-pd-{index}"),
            &crate::session::song_hash(index).unwrap(),
        );
    }
    configure_pd_song(
        crate::pd::song(index).map_or("", |song| song.id),
        crate::pd::ASSET_HASH,
    );
    Ok(())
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
    assigned: Option<String>,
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
            assigned: None,
            checked_ms: 0.,
            #[cfg(feature = "web-network")]
            network: None,
            #[cfg(feature = "web-network")]
            network_group: 1,
        }
    }
}
impl Player {
    pub fn play_coin_cue(&mut self) {
        let data = crate::cue::coin_notes()
            .into_iter()
            .flat_map(|n| {
                [
                    n.start,
                    n.duration,
                    n.channel as f32,
                    n.key as f32,
                    n.velocity as f32,
                    n.program as f32,
                ]
            })
            .collect::<Vec<_>>();
        play_cue(&js_sys::Float32Array::from(data.as_slice()));
    }
    #[cfg(feature = "web-network")]
    pub fn warm_audio(&mut self) {
        let error = enable_audio();
        if !error.is_empty() {
            self.status = error;
        }
    }
    pub fn meters(&self) -> crate::metering::Levels {
        let values = read_levels();
        crate::metering::Levels {
            rms: [
                values.get(0).as_f64().unwrap_or(-100.) as f32,
                values.get(1).as_f64().unwrap_or(-100.) as f32,
            ],
            peak: [
                values.get(2).as_f64().unwrap_or(-100.) as f32,
                values.get(3).as_f64().unwrap_or(-100.) as f32,
            ],
        }
    }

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
    pub fn send_application_input(&self, data: String) {
        if data.len() <= 128 {
            if let Some(n) = &self.network {
                n.request(crate::session::TransportRequest::Application { data });
            }
        }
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
        self.join_endpoint(&endpoint, false);
    }
    /// Pair with an Android BLE clock host, without a WebSocket clock channel.
    #[cfg(feature = "web-network")]
    pub fn join_ble(&mut self) {
        self.join_endpoint("ble://music", false);
    }
    #[cfg(feature = "web-network")]
    pub fn ble_selection_pending(&self) -> bool {
        crate::browser_session::ble_bridge_selection_pending()
    }
    #[cfg(feature = "web-network")]
    pub fn ble_devices(&self) -> Vec<(String, String)> {
        serde_json::from_str::<Vec<serde_json::Value>>(
            &crate::browser_session::ble_bridge_devices_json(),
        )
        .unwrap_or_default()
        .into_iter()
        .filter_map(|device| {
            Some((
                device["id"].as_str()?.to_string(),
                device["name"].as_str()?.to_string(),
            ))
        })
        .collect()
    }
    #[cfg(feature = "web-network")]
    pub fn select_ble_device(&mut self, id: &str) {
        crate::browser_session::select_ble_bridge(id);
    }
    #[cfg(feature = "web-network")]
    /// Join as a transition participant. Refresh readiness while prepared.
    pub fn join_application_session(&mut self, endpoint: &str) {
        self.join_endpoint(endpoint, true);
    }
    /// Refresh a prepared transition, or pass None to withdraw readiness.
    #[cfg(feature = "web-network")]
    pub fn acknowledge_application(&self, token: Option<u32>) {
        if let Some(client) = &self.network {
            client.acknowledge(token);
        }
    }
    #[cfg(feature = "web-network")]
    fn join_endpoint(&mut self, endpoint: &str, participate: bool) {
        self.leave_network();
        self.network_sequence = 0;
        // Keep the gesture for Web Audio, but a silent viewer can still follow cues.
        self.warm_audio();
        match crate::browser_session::Client::connect(endpoint, self.network_group, participate) {
            Ok(n) => self.network = Some(n),
            Err(_) => {
                self.status = "Could not open WebSocket; use the native browser join link".into()
            }
        }
        self.checked_ms = 0.;
    }
    #[cfg(feature = "web-network")]
    pub fn session_clock(&self) -> Option<crate::session::SessionClock> {
        self.network.as_ref()?.session_clock()
    }
    #[cfg(feature = "web-network")]
    pub fn take_snapshot(
        &self,
    ) -> Option<(
        crate::session::ApplicationCue,
        crate::session::ApplicationSnapshot,
    )> {
        self.network.as_ref()?.take_snapshot()
    }
    #[cfg(feature = "web-network")]
    pub fn take_application(&self) -> Option<crate::session::ApplicationCue> {
        self.network.as_ref()?.take_due()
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
        self.assigned = None;
        let index = if crate::portable::playback_song(index).is_some() {
            index
        } else {
            index.min(embedded_songs().len() - 1)
        };
        #[cfg(feature = "web-network")]
        if self.network.as_ref().is_some_and(|n| n.status().active) {
            self.selected = index;
            self.group_selections = [0, 0];
            self.play_together();
            return;
        }
        self.selected = index;
        #[cfg(feature = "pd")]
        if let Some(song) = crate::pd::assigned_file(index) {
            if let Err(error) = self.assign(song) {
                self.status = error.to_string();
            }
            return;
        }
        self.loaded = false;
        self.prepare();
        self.playing = false;
        if self.loaded {
            self.toggle();
        }
    }
    /// Assign and play local .mid/.midi bytes or a standalone .pd patch.
    /// Browser callers supply sibling abstractions/samples in `song.assets`.
    pub fn assign(&mut self, song: crate::portable::AssignedSong) -> anyhow::Result<()> {
        #[cfg(feature = "web-network")]
        if self
            .network
            .as_ref()
            .is_some_and(|network| network.status().active)
        {
            #[cfg(feature = "pd")]
            {
                let index=crate::pd::embedded_assignment_index(&song).ok_or_else(||anyhow::anyhow!("Shared assignments must match files embedded in e_midi's puredata/ or midi/ folder"))?;
                self.selected = index;
                self.request_transport(crate::session::TransportRequest::Play { index });
                return Ok(());
            }
            #[cfg(not(feature = "pd"))]
            anyhow::bail!("Enable the pd feature for shared Pd assignments");
        }
        let format = song.format()?;
        let timeline = song.timeline()?;
        #[cfg(not(feature = "pd"))]
        anyhow::ensure!(
            format == crate::portable::SongFormat::Midi,
            "Enable e_midi's pd feature to play .pd files"
        );
        let data = timeline
            .notes
            .iter()
            .flat_map(|note| {
                [
                    note.start,
                    note.duration,
                    note.channel as f32,
                    note.key as f32,
                    note.velocity as f32,
                    note.program as f32,
                ]
            })
            .collect::<Vec<_>>();
        load_song(
            &js_sys::Float32Array::from(data.as_slice()),
            timeline.duration,
        );
        #[cfg(feature = "pd")]
        if format == crate::portable::SongFormat::PureData {
            configure_assigned_pd(&song)?;
        } else {
            configure_pd_song("", "");
        }
        self.assigned = Some(song.filename);
        self.loaded = true;
        self.playing = false;
        self.toggle();
        Ok(())
    }
    fn prepare(&mut self) {
        #[cfg(feature = "pd")]
        configure_pd_song(
            crate::pd::song(self.selected).map_or("", |song| song.id),
            crate::pd::catalog().asset_hash,
        );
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
        if now - self.checked_ms < if self.playing { 50. } else { 400. } {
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
        let mut status = state.get(1).as_string().unwrap_or_default() + &network_message;
        if let Some(filename) = &self.assigned {
            status.push_str(&format!(" · {filename}"));
        }
        let changed = playing || self.playing != playing || self.status != status;
        self.playing = playing;
        self.status = status;
        changed
    }
}
