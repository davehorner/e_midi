use anyhow::{ensure, Result};
use midly::{MetaMessage, MidiMessage, Smf, Timing, TrackEventKind};
use std::collections::VecDeque;

/// Human-readable labels for the source MIDI track names; preserves other names.
pub fn part_display_name(name: &str) -> String {
    if name.starts_with("up:") {
        "Upper part (higher notes)".into()
    } else if name.starts_with("down:") {
        "Lower part (lower notes)".into()
    } else {
        name.into()
    }
}

type ActiveNote = (f32, u8, u8, u16); // start, velocity, program, source part
type SustainedNote = (u8, f32, u8, u8, u16); // key plus active note fields

#[derive(Clone, Copy)]
pub struct Song {
    pub title: &'static str,
    /// Source filename; Pd entries retain their MIDI transport in `bytes`.
    pub filename: &'static str,
    pub bytes: &'static [u8],
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SongFormat {
    Midi,
    PureData,
}
impl SongFormat {
    pub fn from_filename(name: &str) -> Result<Self> {
        match name
            .rsplit('.')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str()
        {
            "mid" | "midi" => Ok(Self::Midi),
            "pd" => Ok(Self::PureData),
            _ => anyhow::bail!("Unsupported song file; expected .mid, .midi, or .pd"),
        }
    }
}
impl Song {
    pub fn format(&self) -> SongFormat {
        SongFormat::from_filename(self.filename).expect("Embedded song format")
    }
    /// Original MIDI/Pd source; `bytes` remains the scheduling MIDI timeline.
    pub fn source_bytes(&self) -> &'static [u8] {
        #[cfg(feature = "pd")]
        if self.format() == SongFormat::PureData {
            if let Some(asset) = crate::pd::ASSETS
                .iter()
                .find(|asset| asset.name == self.filename)
            {
                return asset.bytes;
            }
        }
        self.bytes
    }
}

/// A locally assigned MIDI file or standalone Pd patch. No backend selection.
#[derive(Clone)]
pub struct AssignedSong {
    pub filename: String,
    pub bytes: Vec<u8>,
    pub assets: Vec<(String, Vec<u8>)>,
    #[cfg(not(target_family = "wasm"))]
    pub path: Option<std::path::PathBuf>,
}
impl AssignedSong {
    pub fn new(filename: &str, bytes: &[u8]) -> Result<Self> {
        let song = Self {
            filename: filename.into(),
            bytes: bytes.to_vec(),
            assets: vec![],
            #[cfg(not(target_family = "wasm"))]
            path: None,
        };
        song.timeline()?;
        Ok(song)
    }
    pub fn format(&self) -> Result<SongFormat> {
        SongFormat::from_filename(&self.filename)
    }
    pub fn timeline(&self) -> Result<Timeline> {
        match self.format()? {
            SongFormat::Midi => parse_midi(&self.bytes),
            SongFormat::PureData => {
                ensure!(
                    std::str::from_utf8(&self.bytes)?
                        .trim_start()
                        .starts_with("#N canvas "),
                    "Invalid Pd patch header"
                );
                #[cfg(feature = "pd")]
                if let Some(song) = self.embedded_pd_song() {
                    return parse_midi(song.timeline);
                }
                Ok(Timeline {
                    notes: vec![],
                    parts: vec![],
                    duration: f32::INFINITY,
                    bar_starts: vec![0.],
                })
            }
        }
    }
    #[cfg(feature = "pd")]
    pub(crate) fn embedded_pd_song(&self) -> Option<&'static pd_runtime::catalog::Song> {
        crate::pd::SONGS.iter().find(|song| {
            song.patch.eq_ignore_ascii_case(&self.filename)
                && crate::pd::ASSETS
                    .iter()
                    .any(|asset| asset.name == song.patch && asset.bytes == self.bytes)
        })
    }
    #[cfg(not(target_family = "wasm"))]
    pub fn from_file(path: impl AsRef<std::path::Path>) -> Result<Self> {
        let path = path.as_ref().canonicalize()?;
        let mut song = Self::new(
            path.file_name()
                .and_then(|n| n.to_str())
                .ok_or_else(|| anyhow::anyhow!("Invalid song filename"))?,
            &std::fs::read(&path)?,
        )?;
        song.path = Some(path);
        Ok(song)
    }
}
macro_rules! song {
    ($title:literal, $file:literal) => {
        Song {
            title: $title,
            filename: concat!($file, ".mid"),
            bytes: include_bytes!(concat!("../midi/", $file, ".mid")),
        }
    };
}
pub static SONGS: &[Song] = &[
    song!("The Entertainer", "0-song-entertainer"),
    song!("Maple Leaf Rag", "1-song-maple"),
    song!("The Easy Winners", "2-song-winners"),
    song!("Alert", "alert"),
    song!("Coin", "coin"),
    song!("Confirm", "confirm"),
    song!("Error", "error"),
    song!("Error 2", "error_2"),
    song!("Notice", "notice"),
    song!("Panic", "panic"),
    song!("Panic 2", "panic_2"),
    song!("Powerup", "powerup"),
    song!("Success", "success"),
    song!("Success 2", "success_2"),
    song!("Warning", "warning"),
];

#[derive(Clone, Copy, Debug)]
pub struct PlaybackNote {
    pub start: f32,
    pub duration: f32,
    pub channel: u8,
    pub key: u8,
    pub velocity: u8,
    pub program: u8,
    pub part: u16,
}

#[derive(Clone, Debug)]
pub struct MusicalPart {
    pub id: u16,
    pub name: String,
    pub channels: Vec<u8>,
    pub programs: Vec<u8>,
    pub note_count: usize,
    pub key_range: (u8, u8),
}
#[derive(Clone, Debug)]
pub struct Timeline {
    pub notes: Vec<PlaybackNote>,
    pub parts: Vec<MusicalPart>,
    pub duration: f32,
    /// Measure starts in seconds, integrated from MIDI ticks, tempo and meter.
    pub bar_starts: Vec<f64>,
}
impl Timeline {
    pub fn bar_at(&self, seconds: f64) -> usize {
        self.bar_starts
            .partition_point(|&t| t <= seconds)
            .saturating_sub(1)
    }
}

/// Merge tracks before integrating tempo, so tempo changes apply globally.
pub fn parse_midi(bytes: &[u8]) -> Result<Timeline> {
    let smf = Smf::parse(bytes)?;
    ensure!(
        smf.header.format != midly::Format::Sequential,
        "Sequential MIDI is unsupported"
    );
    let Timing::Metrical(ticks) = smf.header.timing else {
        anyhow::bail!("Non-metrical MIDI is unsupported")
    };
    ensure!(ticks.as_int() > 0, "Invalid MIDI timing");
    let mut events = Vec::new();
    ensure!(smf.tracks.len() <= 1024, "Too many MIDI tracks");
    let mut names = Vec::new();
    for (part, track) in smf.tracks.iter().enumerate() {
        let name = track
            .iter()
            .find_map(|e| {
                if let TrackEventKind::Meta(MetaMessage::TrackName(n)) = e.kind {
                    Some(String::from_utf8_lossy(n).trim().to_owned())
                } else {
                    None
                }
            })
            .unwrap_or_else(|| format!("Track {}", part + 1));
        names.push(name);
        let mut tick = 0u64;
        for event in track {
            tick += event.delta.as_int() as u64;
            events.push((tick, event.kind, part as u16));
        }
    }
    events.sort_by_key(|e| e.0);
    let mut active: Vec<VecDeque<ActiveNote>> = (0..2048).map(|_| VecDeque::new()).collect();
    let mut held: Vec<Vec<SustainedNote>> = (0..16).map(|_| Vec::new()).collect();
    let mut sustain = [false; 16];
    let mut programs = [0u8; 16];
    let mut notes = Vec::new();
    let (mut previous, mut seconds, mut tempo) = (0, 0f64, 500_000u32);
    let finish =
        |notes: &mut Vec<PlaybackNote>, channel, key, start, velocity, program, end: f32, part| {
            notes.push(PlaybackNote {
                start,
                duration: (end - start).max(0.015),
                channel,
                key,
                velocity,
                program,
                part,
            });
        };
    for &(tick, event, part) in &events {
        seconds += (tick - previous) as f64 * tempo as f64 / ticks.as_int() as f64 / 1_000_000.;
        previous = tick;
        let now = seconds as f32;
        match event {
            TrackEventKind::Meta(MetaMessage::Tempo(t)) => {
                ensure!(t.as_int() > 0, "Invalid tempo");
                tempo = t.as_int();
            }
            TrackEventKind::Midi { channel, message } => {
                let ch = channel.as_int() as usize;
                match message {
                    MidiMessage::ProgramChange { program } => programs[ch] = program.as_int(),
                    MidiMessage::NoteOn { key, vel } if vel.as_int() > 0 => active
                        [ch * 128 + key.as_int() as usize]
                        .push_back((now, vel.as_int(), programs[ch], part)),
                    MidiMessage::NoteOff { key, .. } | MidiMessage::NoteOn { key, .. } => {
                        let queue = &mut active[ch * 128 + key.as_int() as usize];
                        let note = queue
                            .iter()
                            .position(|n| n.3 == part)
                            .and_then(|i| queue.remove(i));
                        if let Some((start, vel, program, note_part)) = note {
                            if sustain[ch] {
                                held[ch].push((key.as_int(), start, vel, program, note_part));
                            } else {
                                finish(
                                    &mut notes,
                                    ch as u8,
                                    key.as_int(),
                                    start,
                                    vel,
                                    program,
                                    now,
                                    note_part,
                                );
                            }
                        }
                    }
                    MidiMessage::Controller { controller, value } if controller.as_int() == 64 => {
                        sustain[ch] = value.as_int() >= 64;
                        if !sustain[ch] {
                            for (key, start, vel, program, note_part) in held[ch].drain(..) {
                                finish(
                                    &mut notes, ch as u8, key, start, vel, program, now, note_part,
                                );
                            }
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    for (i, queue) in active.iter_mut().enumerate() {
        for (start, vel, program, part) in queue.drain(..) {
            finish(
                &mut notes,
                (i / 128) as u8,
                (i % 128) as u8,
                start,
                vel,
                program,
                seconds as f32,
                part,
            );
        }
    }
    for (ch, queue) in held.iter_mut().enumerate() {
        for (key, start, vel, program, part) in queue.drain(..) {
            finish(
                &mut notes,
                ch as u8,
                key,
                start,
                vel,
                program,
                seconds as f32,
                part,
            );
        }
    }
    notes.sort_by(|a, b| a.start.total_cmp(&b.start));
    let duration = notes
        .iter()
        .map(|n| n.start + n.duration)
        .fold(0f32, f32::max);
    #[cfg(feature = "pd")]
    let duration = crate::pd::catalog()
        .songs
        .iter()
        .find(|song| song.timeline == bytes)
        .map_or(duration, |song| duration.max(song.duration_seconds));
    ensure!(
        !notes.is_empty() && duration.is_finite(),
        "MIDI contains no playable notes"
    );
    let mut parts = Vec::new();
    for (id, name) in names.into_iter().enumerate() {
        let selected: Vec<_> = notes.iter().filter(|n| n.part == id as u16).collect();
        if selected.is_empty() {
            continue;
        }
        let mut channels: Vec<_> = selected.iter().map(|n| n.channel).collect();
        channels.sort();
        channels.dedup();
        let mut programs: Vec<_> = selected.iter().map(|n| n.program).collect();
        programs.sort();
        programs.dedup();
        parts.push(MusicalPart {
            id: id as u16,
            name,
            channels,
            programs,
            note_count: selected.len(),
            key_range: (
                selected.iter().map(|n| n.key).min().unwrap(),
                selected.iter().map(|n| n.key).max().unwrap(),
            ),
        });
    }
    let bar_events: Vec<_> = events
        .iter()
        .map(|&(tick, event, _)| (tick, event))
        .collect();
    Ok(Timeline {
        notes,
        parts,
        duration: duration + 0.25,
        bar_starts: bar_boundaries(&bar_events, ticks.as_int(), (duration + 0.25) as f64)?,
    })
}

fn bar_boundaries(events: &[(u64, TrackEventKind<'_>)], ppq: u16, end: f64) -> Result<Vec<f64>> {
    let (mut previous, mut seconds, mut tempo) = (0u64, 0f64, 500_000u32);
    let mut bar_ticks = ppq as f64 * 4.; // MIDI's default meter is 4/4.
    let mut next = 0f64;
    let mut bars = Vec::new();
    for &(tick, event) in events {
        let per_tick = tempo as f64 / ppq as f64 / 1_000_000.;
        while next <= tick as f64 {
            ensure!(bars.len() < 100_000, "Too many MIDI bars");
            bars.push(seconds + (next - previous as f64) * per_tick);
            next += bar_ticks;
        }
        seconds += (tick - previous) as f64 * per_tick;
        previous = tick;
        match event {
            TrackEventKind::Meta(MetaMessage::Tempo(t)) => {
                ensure!(t.as_int() > 0, "Invalid tempo");
                tempo = t.as_int();
            }
            TrackEventKind::Meta(MetaMessage::TimeSignature(n, d, _, _)) => {
                ensure!(n > 0 && d <= 10, "Unsupported MIDI time signature");
                // A meter change begins a new measure, including when it truncates the old one.
                if bars.last().is_none_or(|last| (seconds - last).abs() > 1e-8) {
                    ensure!(bars.len() < 100_000, "Too many MIDI bars");
                    bars.push(seconds);
                }
                bar_ticks = ppq as f64 * n as f64 * 4. / (1u32 << d) as f64;
                next = tick as f64 + bar_ticks;
            }
            _ => {}
        }
    }
    let per_tick = tempo as f64 / ppq as f64 / 1_000_000.;
    while seconds + (next - previous as f64) * per_tick < end {
        ensure!(bars.len() < 100_000, "Too many MIDI bars");
        bars.push(seconds + (next - previous as f64) * per_tick);
        next += bar_ticks;
    }
    Ok(bars)
}

#[cfg(feature = "pd")]
static CATALOG: std::sync::OnceLock<Vec<Song>> = std::sync::OnceLock::new();
pub fn embedded_songs() -> &'static [Song] {
    #[cfg(feature = "pd")]
    {
        CATALOG.get_or_init(|| {
            SONGS
                .iter()
                .copied()
                .chain(crate::pd::catalog().songs.iter().map(|song| Song {
                    title: song.title,
                    filename: song.patch,
                    bytes: song.timeline,
                }))
                .collect()
        })
    }
    #[cfg(not(feature = "pd"))]
    {
        SONGS
    }
}
/// Resolve a catalog song or a standalone patch embedded in puredata/.
pub fn playback_song(index: usize) -> Option<Song> {
    if let Some(song) = embedded_songs().get(index) {
        return Some(*song);
    }
    #[cfg(feature = "pd")]
    if let Some(asset) = index
        .checked_sub(crate::pd::FILE_INDEX_BASE)
        .and_then(|i| crate::pd::ASSETS.get(i))
        .filter(|asset| asset.name.to_ascii_lowercase().ends_with(".pd"))
    {
        return Some(Song {
            title: asset.name,
            filename: asset.name,
            bytes: asset.bytes,
        });
    }
    None
}
pub fn playback_timeline(index: usize) -> Result<Timeline> {
    #[cfg(feature = "pd")]
    if let Some(song) = crate::pd::assigned_file(index) {
        return song.timeline();
    }
    parse_midi(
        playback_song(index)
            .ok_or_else(|| anyhow::anyhow!("Unknown song"))?
            .bytes,
    )
}
/// Small, shared metadata cache; avoids reparsing MIDI when rendering controls.
pub fn song_parts(index: usize) -> &'static [MusicalPart] {
    static PARTS: std::sync::OnceLock<Vec<Vec<MusicalPart>>> = std::sync::OnceLock::new();
    &PARTS.get_or_init(|| {
        embedded_songs()
            .iter()
            .map(|s| parse_midi(s.bytes).map(|t| t.parts).unwrap_or_default())
            .collect()
    })[index.min(embedded_songs().len() - 1)]
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn overlapping_same_channel_notes_retain_their_source_parts() {
        use midly::{Format, Header, TrackEvent};
        let track = |length| {
            vec![
                TrackEvent {
                    delta: 0.into(),
                    kind: TrackEventKind::Midi {
                        channel: 0.into(),
                        message: MidiMessage::NoteOn {
                            key: 60.into(),
                            vel: 100.into(),
                        },
                    },
                },
                TrackEvent {
                    delta: length,
                    kind: TrackEventKind::Midi {
                        channel: 0.into(),
                        message: MidiMessage::NoteOff {
                            key: 60.into(),
                            vel: 0.into(),
                        },
                    },
                },
            ]
        };
        let smf = Smf {
            header: Header::new(Format::Parallel, Timing::Metrical(480.into())),
            tracks: vec![track(480.into()), track(240.into())],
        };
        let mut bytes = Vec::new();
        smf.write_std(&mut bytes).unwrap();
        let s = parse_midi(&bytes).unwrap();
        assert_eq!(s.parts.len(), 2);
        assert_eq!(s.notes.iter().find(|n| n.part == 0).unwrap().duration, 0.5);
        assert_eq!(s.notes.iter().find(|n| n.part == 1).unwrap().duration, 0.25);
    }
    #[test]
    fn bars_follow_meter_and_tempo_changes() {
        use midly::{Format, Header, TrackEvent};
        let midi = Smf {
            header: Header::new(Format::SingleTrack, Timing::Metrical(480.into())),
            tracks: vec![vec![
                TrackEvent {
                    delta: 0.into(),
                    kind: TrackEventKind::Meta(MetaMessage::TimeSignature(2, 2, 24, 8)),
                },
                TrackEvent {
                    delta: 960.into(),
                    kind: TrackEventKind::Meta(MetaMessage::TimeSignature(3, 2, 24, 8)),
                },
                TrackEvent {
                    delta: 480.into(),
                    kind: TrackEventKind::Meta(MetaMessage::Tempo(1_000_000.into())),
                },
                TrackEvent {
                    delta: 2400.into(),
                    kind: TrackEventKind::Meta(MetaMessage::EndOfTrack),
                },
            ]],
        };
        let mut events = Vec::new();
        let mut tick = 0;
        for e in &midi.tracks[0] {
            tick += e.delta.as_int() as u64;
            events.push((tick, e.kind));
        }
        assert_eq!(
            bar_boundaries(&events, 480, 6.75).unwrap(),
            vec![0., 1., 3.5, 6.5]
        );
    }
    #[test]
    fn embedded_library_parses_with_finite_ordered_notes() {
        assert_eq!(SONGS.len(), 15);
        let bytes: usize = SONGS.iter().map(|s| s.bytes.len()).sum();
        assert!(bytes < 70_000);
        for (i, song) in SONGS.iter().enumerate() {
            let t = parse_midi(song.bytes).unwrap_or_else(|e| panic!("{}: {e}", song.title));
            assert!(t.duration > 0. && t.duration < 900.);
            if i < 3 {
                assert!(t.notes.len() > 500 && t.duration > 30.);
            }
            assert!(t.notes.windows(2).all(|n| n[0].start <= n[1].start));
            assert!(t.notes.iter().all(|n| n.start.is_finite()
                && n.duration > 0.
                && n.velocity > 0
                && n.key < 128
                && n.channel < 16
                && n.program < 128));
        }
    }
}
