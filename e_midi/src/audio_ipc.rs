//! Legacy JSON event compatibility over the original iceoryx2 payload type.
use crate::audio::Engine;
use e_midi_shared::ipc::{Event, IpcPayload};
use iceoryx2::prelude::*;
use std::sync::{mpsc, Mutex, Weak};
use std::time::Duration;

pub(crate) fn start(state: Weak<Mutex<Engine>>, name: String, notes: mpsc::Receiver<Event>) {
    std::thread::spawn(move || {
        if let Err(error) = run(&state, &name, notes) {
            if let Some(s) = state.upgrade() {
                s.lock().unwrap().ipc_error(format!("IPC: {error}"));
            }
        }
    });
}
fn run(
    state: &Weak<Mutex<Engine>>,
    name: &str,
    notes: mpsc::Receiver<Event>,
) -> anyhow::Result<()> {
    let node = NodeBuilder::new()
        .create::<ipc::Service>()
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    let service = node
        .service_builder(&ServiceName::new(name)?)
        .publish_subscribe::<IpcPayload>()
        .max_publishers(16)
        .max_subscribers(16)
        .open_or_create()
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    let publisher = service
        .publisher_builder()
        .create()
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    let subscriber = service
        .subscriber_builder()
        .create()
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    if let Some(s) = state.upgrade() {
        s.lock().unwrap().ipc_error("IPC connected".into());
    }
    let mut count = 0;
    loop {
        let Some(s) = state.upgrade() else {
            return Ok(());
        };
        while let Some(sample) = subscriber.receive().map_err(|e| anyhow::anyhow!("{e:?}"))? {
            let payload = sample.payload();
            let end = payload
                .iter()
                .position(|b| *b == 0)
                .unwrap_or(payload.len());
            let events = serde_json::from_slice::<Event>(&payload[..end])
                .map(|e| vec![e])
                .or_else(|_| serde_json::from_slice::<Vec<Event>>(&payload[..end]));
            if let Ok(events) = events {
                for event in events {
                    for reply in s.lock().unwrap().ipc_command(event) {
                        let _ = publisher.send_copy(encode(&reply)?);
                    }
                }
            }
        }
        for event in notes.try_iter().take(256) {
            let _ = publisher.send_copy(encode(&event)?);
        }
        if count % 25 == 0 {
            let _ = publisher.send_copy(encode(&s.lock().unwrap().ipc_state())?);
        }
        count += 1;
        drop(s);
        std::thread::sleep(Duration::from_millis(20));
    }
}
fn encode(event: &Event) -> anyhow::Result<IpcPayload> {
    let json = serde_json::to_vec(event)?;
    anyhow::ensure!(json.len() <= 4096, "IPC payload too large");
    // Old subscribers parse the whole fixed buffer; JSON accepts trailing spaces.
    let mut payload = [b' '; 4096];
    payload[..json.len()].copy_from_slice(&json);
    Ok(payload)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_payload_round_trips_across_processes() {
        let name = format!(
            "e_midi_audio_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let mut player = crate::audio::Player::default();
        player.enable_ipc_named(&name);
        for _ in 0..250 {
            if player.ipc_status() == "IPC connected" {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(player.ipc_status(), "IPC connected");
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "audio_ipc::tests::legacy_client_child",
                "--ignored",
                "--nocapture",
            ])
            .env("EMIDI_IPC_TEST_SERVICE", name)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
    }
    #[test]
    #[ignore = "invoked as a separate legacy-client process"]
    fn legacy_client_child() {
        let name = std::env::var("EMIDI_IPC_TEST_SERVICE").unwrap();
        let node = NodeBuilder::new().create::<ipc::Service>().unwrap();
        let service = node
            .service_builder(&ServiceName::new(&name).unwrap())
            .publish_subscribe::<IpcPayload>()
            .open()
            .unwrap();
        let publisher = service.publisher_builder().create().unwrap();
        let subscriber = service.subscriber_builder().create().unwrap();
        // Existing publisher's exact zero-padded payload encoding.
        let request =
            e_midi_shared::ipc::serialize_to_payload(&Event::MidiCommandSongListRequest {
                timestamp: 1,
            })
            .unwrap();
        for _ in 0..100 {
            publisher.send_copy(request).unwrap();
            std::thread::sleep(Duration::from_millis(20));
            while let Some(sample) = subscriber.receive().unwrap() {
                // Existing subscriber parses the entire fixed-sized buffer.
                if let Ok(Event::MidiSongListUpdated { song_count, .. }) =
                    serde_json::from_slice::<Event>(sample.payload())
                {
                    assert_eq!(song_count, 15);
                    return;
                }
            }
        }
        panic!("No compatible song-list reply from the audio player");
    }
}
