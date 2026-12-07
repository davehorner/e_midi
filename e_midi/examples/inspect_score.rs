use e_midi::portable::{embedded_songs, parse_midi};
use midly::{MetaMessage, MidiMessage, Smf, TrackEventKind};
use std::collections::BTreeMap;
fn main() {
    for song in &embedded_songs()[..3] {
        let smf = Smf::parse(song.bytes).unwrap();
        let score = parse_midi(song.bytes).unwrap();
        println!(
            "\n{}: {:?}, {:.2}s, {} tracks, {} bars",
            song.title,
            smf.header.timing,
            score.duration,
            smf.tracks.len(),
            score.bar_starts.len()
        );
        for (i, track) in smf.tracks.iter().enumerate() {
            let mut tick = 0u64;
            let mut channels = BTreeMap::<u8, (usize, u8, u8)>::new();
            let mut programs = BTreeMap::new();
            for e in track {
                tick += e.delta.as_int() as u64;
                match e.kind {
                    TrackEventKind::Meta(m) => match m {
                        MetaMessage::TrackName(t)
                        | MetaMessage::InstrumentName(t)
                        | MetaMessage::Marker(t)
                        | MetaMessage::CuePoint(t)
                        | MetaMessage::Lyric(t) => println!(
                            "  track {i} tick {tick}: {:?} {:?}",
                            m,
                            String::from_utf8_lossy(t)
                        ),
                        MetaMessage::TimeSignature(..) | MetaMessage::Tempo(..) => {
                            println!("  track {i} tick {tick}: {m:?}")
                        }
                        _ => {}
                    },
                    TrackEventKind::Midi { channel, message } => match message {
                        MidiMessage::NoteOn { key, vel } if vel.as_int() > 0 => {
                            let v = channels.entry(channel.as_int()).or_insert((0, 127, 0));
                            v.0 += 1;
                            v.1 = v.1.min(key.as_int());
                            v.2 = v.2.max(key.as_int());
                        }
                        MidiMessage::ProgramChange { program } => {
                            programs.insert(channel.as_int(), program.as_int());
                        }
                        _ => {}
                    },
                    _ => {}
                }
            }
            println!("  track {i}: channels(notes,min_key,max_key)={channels:?} programs={programs:?} ticks={tick}");
        }
    }
}
