//! Live output-device regression for switching MIDI/Pd and transport controls.
use e_midi::{
    audio::Player,
    portable::{embedded_songs, AssignedSong},
};
use std::{thread::sleep, time::Duration};
fn wait(player: &mut Player, ms: u64) {
    for _ in 0..ms / 50 {
        sleep(Duration::from_millis(50));
        player.poll();
        assert!(!player.status.starts_with("Audio:"), "{}", player.status);
    }
}
fn main() {
    let mut player = Player::default();
    for round in 0..3 {
        for index in [0, 15, 1, 16, 2, 17, 0, 18, 1, 19] {
            let song = &embedded_songs()[index];
            player
                .assign(AssignedSong::new(song.filename, song.source_bytes()).unwrap())
                .unwrap();
            assert!(player.position_seconds() < 0.2);
            wait(&mut player, 700);
            assert!(player.playing && player.position_seconds() > 0.3);
            player.pause();
            wait(&mut player, 150);
            let paused = player.position_seconds();
            wait(&mut player, 200);
            assert!((player.position_seconds() - paused).abs() < 0.01);
            assert_eq!(player.meters().peak, [-100.; 2]);
            player.toggle();
            wait(&mut player, 350);
            assert!(player.playing && player.position_seconds() > paused + 0.2);
            player.mute();
            wait(&mut player, 150);
            assert_eq!(player.meters().peak, [-100.; 2]);
            // Selection must preserve mute and volume across renderer changes.
            player.change_volume(-100);
            player.select(if index < 15 { 15 } else { 0 });
            wait(&mut player, 150);
            assert!(player.muted);
            assert_eq!(player.volume, 0);
            player.mute();
            wait(&mut player, 150);
            assert_eq!(player.meters().rms, [-100.; 2]);
            player.change_volume(40);
            wait(&mut player, 350);
            assert!(
                player.meters().peak.iter().all(|v| *v > -65.),
                "Volume restore produced no stereo output: {}",
                player.status
            );
            println!("PASS transition {round} {index}: {}", player.status);
        }
    }
    player.pause();
    wait(&mut player, 150);
    assert_eq!(player.meters().peak, [-100.; 2]);
}
