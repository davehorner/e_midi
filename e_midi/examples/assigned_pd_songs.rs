//! Real desktop audio-device regression through the public assignment API.
use e_midi::{
    audio::Player,
    portable::{embedded_songs, AssignedSong},
};
use std::{thread::sleep, time::Duration};
fn main() {
    let mut player = Player::default();
    let mut results = vec![];
    for entry in &embedded_songs()[e_midi::pd::MIDI_SONGS..] {
        let song = AssignedSong::new(entry.filename, entry.source_bytes()).unwrap();
        let duration = song.timeline().unwrap().duration;
        assert!(duration.is_finite());
        assert!(
            song.assets.is_empty(),
            "Companions must resolve automatically from puredata"
        );
        player.assign(song).unwrap();
        let mut levels = vec![];
        for _ in 0..8 {
            sleep(Duration::from_millis(300));
            player.poll();
            levels.push(player.meters());
        }
        assert!(player.playing, "{}: {}", entry.filename, player.status);
        for channel in 0..2 {
            assert!(
                levels
                    .iter()
                    .any(|v| v.rms[channel] > -65. && v.peak[channel] > -65.),
                "{} channel {channel} missing output",
                entry.filename
            );
        }
        let before = player.position_seconds();
        player.mute();
        sleep(Duration::from_millis(400));
        player.poll();
        assert_eq!(player.meters().rms, [-100.; 2]);
        assert_eq!(player.meters().peak, [-100.; 2]);
        assert!(player.position_seconds() > before + 0.2);
        player.mute();
        sleep(Duration::from_millis(350));
        player.poll();
        assert!(player.meters().peak.iter().all(|v| *v > -65.));
        player.pause();
        sleep(Duration::from_millis(100));
        let paused = player.position_seconds();
        sleep(Duration::from_millis(200));
        assert!((player.position_seconds() - paused).abs() < 0.01);
        assert_eq!(player.meters().rms, [-100.; 2]);
        let result = serde_json::json!({"filename":entry.filename,"status":player.status,"duration":duration,"position":paused,"rms":levels.iter().map(|v|v.rms).collect::<Vec<_>>(),"peak":levels.iter().map(|v|v.peak).collect::<Vec<_>>(),"passed":true});
        println!("PASS assigned {}", entry.filename);
        results.push(result);
    }
    player.pause();
    if let Some(path) = std::env::args().nth(1) {
        std::fs::write(path, serde_json::to_string_pretty(&results).unwrap()).unwrap();
    }
    assert_eq!(results.len(), e_midi::pd::SONGS.len());
}
