//! Actual CPAL audio + LAN discovery smoke test; uses the same library as the viewer.
//! cargo run -p e_midi --example network_session --no-default-features --features zeroconf-discovery -- host
use e_midi::{audio::Player, network::Options};
use std::time::{Duration, Instant};
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let host = args.get(1).is_some_and(|s| s == "host");
    // Optional duration allows drift tests longer than the default smoke run.
    let seconds = args
        .get(2)
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|s| *s >= 30)
        .unwrap_or(110);
    let mut p = Player::default();
    p.start_network(if host {
        Options::host()
    } else {
        Options::join(args.get(3).cloned())
    });
    let start = Instant::now();
    let mut played = false;
    let mut paused = false;
    while start.elapsed() < Duration::from_secs(seconds) {
        p.poll();
        let s = p.network_status();
        println!("{}", serde_json::to_string(&s).unwrap());
        println!(
            "EMIDI_OUTPUT {}",
            serde_json::json!({"selected":p.selected,"playing":p.playing,"position":p.position_seconds(),"rms":p.meters().rms,"peak":p.meters().peak})
        );
        if !s.active {
            break;
        }
        if host && !played && s.ready > 0 {
            #[cfg(feature = "pd")]
            if let Some(filename) = args.get(4).filter(|name| name.ends_with(".pd")) {
                let index = e_midi::pd::file_index(filename).expect("Embedded Pd file");
                let song = e_midi::pd::assigned_file(index).expect("Standalone embedded Pd entry");
                p.assign(song).expect("Shared assignment");
                played = true;
            }
            if !played {
                p.select(args.get(4).and_then(|s| s.parse().ok()).unwrap_or(0));
                p.play_together();
                played = true;
            }
        }
        if host && played && !paused && start.elapsed() > Duration::from_secs(seconds - 20) {
            p.pause_together();
            paused = true;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    p.leave_network();
    p.pause();
}
