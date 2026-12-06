use anyhow::{ensure, Result};
use midly::{MetaMessage, MidiMessage, Smf, Timing, TrackEventKind};
use std::collections::VecDeque;

pub struct Song {
    pub title: &'static str,
    pub bytes: &'static [u8],
}
macro_rules! song {
    ($title:literal, $file:literal) => {
        Song {
            title: $title,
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
}
pub struct Timeline {
    pub notes: Vec<PlaybackNote>,
    pub duration: f32,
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
    for track in &smf.tracks {
        let mut tick = 0u64;
        for event in track {
            tick += event.delta.as_int() as u64;
            events.push((tick, event.kind));
        }
    }
    events.sort_by_key(|e| e.0);
    let mut active: Vec<VecDeque<(f32, u8, u8)>> = (0..2048).map(|_| VecDeque::new()).collect();
    let mut held: Vec<Vec<(u8, f32, u8, u8)>> = (0..16).map(|_| Vec::new()).collect();
    let mut sustain = [false; 16];
    let mut programs = [0u8; 16];
    let mut notes = Vec::new();
    let (mut previous, mut seconds, mut tempo) = (0, 0f64, 500_000u32);
    let finish =
        |notes: &mut Vec<PlaybackNote>, channel, key, start, velocity, program, end: f32| {
            notes.push(PlaybackNote {
                start,
                duration: (end - start).max(0.015),
                channel,
                key,
                velocity,
                program,
            });
        };
    for (tick, event) in events {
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
                        .push_back((now, vel.as_int(), programs[ch])),
                    MidiMessage::NoteOff { key, .. } | MidiMessage::NoteOn { key, .. } => {
                        if let Some((start, vel, program)) =
                            active[ch * 128 + key.as_int() as usize].pop_front()
                        {
                            if sustain[ch] {
                                held[ch].push((key.as_int(), start, vel, program));
                            } else {
                                finish(
                                    &mut notes,
                                    ch as u8,
                                    key.as_int(),
                                    start,
                                    vel,
                                    program,
                                    now,
                                );
                            }
                        }
                    }
                    MidiMessage::Controller { controller, value } if controller.as_int() == 64 => {
                        sustain[ch] = value.as_int() >= 64;
                        if !sustain[ch] {
                            for (key, start, vel, program) in held[ch].drain(..) {
                                finish(&mut notes, ch as u8, key, start, vel, program, now);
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
        for (start, vel, program) in queue.drain(..) {
            finish(
                &mut notes,
                (i / 128) as u8,
                (i % 128) as u8,
                start,
                vel,
                program,
                seconds as f32,
            );
        }
    }
    for (ch, queue) in held.iter_mut().enumerate() {
        for (key, start, vel, program) in queue.drain(..) {
            finish(
                &mut notes,
                ch as u8,
                key,
                start,
                vel,
                program,
                seconds as f32,
            );
        }
    }
    notes.sort_by(|a, b| a.start.total_cmp(&b.start));
    let duration = notes
        .iter()
        .map(|n| n.start + n.duration)
        .fold(0f32, f32::max);
    ensure!(
        !notes.is_empty() && duration.is_finite(),
        "MIDI contains no playable notes"
    );
    Ok(Timeline {
        notes,
        duration: duration + 0.25,
    })
}

pub fn embedded_songs() -> &'static [Song] {
    SONGS
}
#[cfg(test)]
mod tests {
    use super::*;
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
