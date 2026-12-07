//! Actual CPAL audio + LAN discovery smoke test; uses the same library as the viewer.
//! cargo run -p e_midi --example network_session --no-default-features --features zeroconf-discovery -- host
use e_midi::{audio::Player, network::Options};
use std::time::{Duration, Instant};
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let host = args.get(1).is_some_and(|s| s == "host");
    let mut p = Player::default();
    p.start_network(if host {
        Options::host()
    } else {
        Options::join(None)
    });
    let start = Instant::now();
    let mut played = false;
    let mut paused = false;
    while start.elapsed() < Duration::from_secs(110) {
        p.poll();
        let s = p.network_status();
        println!("{}", serde_json::to_string(&s).unwrap());
        if !s.active {
            break;
        }
        if host && !played && s.ready > 0 {
            p.select(0);
            p.play_together();
            played = true;
        }
        if host && played && !paused && start.elapsed() > Duration::from_secs(90) {
            p.pause_together();
            paused = true;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    p.leave_network();
    p.pause();
}
