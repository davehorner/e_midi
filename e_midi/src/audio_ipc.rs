//! Legacy JSON event compatibility over the original iceoryx2 payload type.
use crate::audio::Engine;
use e_midi_shared::ipc::{Event, IpcPayload};
use iceoryx2::prelude::*;
use std::sync::{mpsc, Mutex, Weak};
use std::time::{Duration, Instant};

pub(crate) fn start(state: Weak<Mutex<Engine>>, name: String, notes: mpsc::Receiver<Event>) {
    std::thread::spawn(move || {
        let diagnostics = Diagnostics::new();
        diagnostics.record(serde_json::json!({"event":"startup","service":name,"iceoryx2":"0.10.1","os":std::env::consts::OS,"arch":std::env::consts::ARCH}));
        if let Err(error) = run(&state, &name, notes, &diagnostics) {
            diagnostics.record(serde_json::json!({"event":"failed","error":format!("{error:#}")}));
            if let Some(s) = state.upgrade() {
                s.lock().unwrap().ipc_error(format!(
                    "IPC: {error}; diagnostics: {}",
                    diagnostics
                        .path
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|| "application log".into())
                ));
            }
        }
    });
}
fn run(
    state: &Weak<Mutex<Engine>>,
    name: &str,
    notes: mpsc::Receiver<Event>,
    diagnostics: &Diagnostics,
) -> anyhow::Result<()> {
    let started = Instant::now();
    let node = NodeBuilder::new()
        .create::<ipc::Service>()
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    diagnostics.record(serde_json::json!({"event":"node_created","elapsed_ms":started.elapsed().as_millis(),"node":format!("{:?}",node.id()),"config":format!("{:?}",node.config())}));
    let open = |bus: &str| {
        node.service_builder(&ServiceName::new(bus).expect("validated IPC service name"))
            .publish_subscribe::<IpcPayload>()
            .max_publishers(16)
            .max_subscribers(16)
            .open_or_create()
    };
    ServiceName::new(name)?;
    let (service, selected_bus) = open_resilient(
        name,
        open,
        || {
            // The library checks process liveness. Never force-remove a live bus.
            let mut nodes = Vec::new();
            let listed = Node::<ipc::Service>::list(node.config(), |state| {
                if nodes.len() < 32 {
                    nodes.push(format!("{state:?}"));
                }
                CallbackProgression::Continue
            });
            diagnostics.record(serde_json::json!({"event":"nodes_before_cleanup","nodes":nodes,"listing_result":format!("{listed:?}")}));
            let result = node.try_cleanup_dead_nodes();
            diagnostics.record(serde_json::json!({"event":"cleanup","cleaned":result.cleanups,"failed":result.failed_cleanups}));
        },
        diagnostics,
    )?;
    let publisher = service
        .publisher_builder()
        .create()
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    let subscriber = service
        .subscriber_builder()
        .create()
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    if let Some(s) = state.upgrade() {
        s.lock().unwrap().ipc_error(if selected_bus != name {
            format!("IPC connected (recovery bus: {selected_bus})")
        } else {
            "IPC connected".into()
        });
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
// Keep incomplete services intact: another process could still be creating one.
fn open_resilient<T>(
    name: &str,
    mut open: impl FnMut(
        &str,
    ) -> Result<
        T,
        iceoryx2::service::builder::publish_subscribe::PublishSubscribeOpenOrCreateError,
    >,
    mut cleanup: impl FnMut(),
    diagnostics: &Diagnostics,
) -> anyhow::Result<(T, String)> {
    use iceoryx2::service::builder::publish_subscribe::{
        PublishSubscribeOpenError, PublishSubscribeOpenOrCreateError as Error,
    };
    let candidates = std::iter::once(name.to_owned())
        .chain(std::iter::once(name.to_owned()))
        .chain((1..=4).map(|version| format!("{name}_recovery_v{version}")));
    for (attempt, bus) in candidates.enumerate() {
        ServiceName::new(&bus)?;
        let started = Instant::now();
        let result = open(&bus);
        diagnostics.record(serde_json::json!({"event":"open","attempt":attempt+1,"service":bus,"elapsed_ms":started.elapsed().as_millis(),"result":result.as_ref().map(|_|"connected").map_err(|e|format!("{e:?}"))}));
        match result {
            Ok(service) => return Ok((service, bus)),
            Err(Error::PublishSubscribeOpenError(PublishSubscribeOpenError::HangsInCreation)) => {
                if attempt < 5 {
                    cleanup();
                }
            }
            Err(error) => return Err(anyhow::anyhow!("IPC service {bus}: {error:?}")),
        }
    }
    anyhow::bail!("IPC services {name} and recovery_v1 through recovery_v4 all hang in creation")
}
struct Diagnostics {
    path: Option<std::path::PathBuf>,
}
impl Diagnostics {
    fn new() -> Self {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = std::env::var_os("EMIDI_IPC_DIAGNOSTICS")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::env::temp_dir()
                    .join(format!("e_midi-ipc-{}-{stamp}.jsonl", std::process::id()))
            });
        log::info!("IPC diagnostics: {}", path.display());
        Self { path: Some(path) }
    }
    fn record(&self, mut event: serde_json::Value) {
        use std::io::Write;
        event["pid"] = std::process::id().into();
        event["unix_ms"] = serde_json::json!(std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis());
        log::info!("IPC diagnostic: {event}");
        if let Some(path) = &self.path {
            let result = (|| -> std::io::Result<()> {
                let mut file = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path)?;
                writeln!(file, "{event}")
            })();
            if let Err(error) = result {
                log::warn!("Cannot write IPC diagnostics {}: {error}", path.display());
            }
        }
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
    fn incomplete_service_retries_cleanup_then_uses_shared_recovery_bus() {
        use iceoryx2::service::builder::publish_subscribe::{
            PublishSubscribeOpenError, PublishSubscribeOpenOrCreateError as Error,
        };
        let mut calls = Vec::new();
        let cleaned = std::cell::Cell::new(false);
        let (name, recovered) = open_resilient(
            "test_bus",
            |name| {
                calls.push(name.to_owned());
                if name == "test_bus" {
                    Err(Error::PublishSubscribeOpenError(
                        PublishSubscribeOpenError::HangsInCreation,
                    ))
                } else {
                    Ok(name.to_owned())
                }
            },
            || cleaned.set(true),
            &Diagnostics { path: None },
        )
        .unwrap();
        assert!(cleaned.get());
        assert_eq!(recovered, "test_bus_recovery_v1");
        assert_eq!(calls, ["test_bus", "test_bus", "test_bus_recovery_v1"]);
        assert_eq!(name, "test_bus_recovery_v1");
        let (_, recovered) = open_resilient(
            "healthy",
            |_| Ok(()),
            || panic!("Must not touch a live service"),
            &Diagnostics { path: None },
        )
        .unwrap();
        assert_eq!(recovered, "healthy");
    }
    #[test]
    fn recovery_is_bounded_and_can_reach_v4() {
        use iceoryx2::service::builder::publish_subscribe::{
            PublishSubscribeOpenError, PublishSubscribeOpenOrCreateError as Error,
        };
        for success in [true, false] {
            let mut calls = Vec::new();
            let result = open_resilient(
                "test",
                |bus| {
                    calls.push(bus.to_owned());
                    if success && bus.ends_with("_v4") {
                        Ok(())
                    } else {
                        Err(Error::PublishSubscribeOpenError(
                            PublishSubscribeOpenError::HangsInCreation,
                        ))
                    }
                },
                || {},
                &Diagnostics { path: None },
            );
            assert_eq!(
                calls,
                [
                    "test",
                    "test",
                    "test_recovery_v1",
                    "test_recovery_v2",
                    "test_recovery_v3",
                    "test_recovery_v4"
                ]
            );
            if success {
                assert_eq!(result.unwrap().1, "test_recovery_v4");
            } else {
                assert!(result.unwrap_err().to_string().contains("all hang"));
            }
        }
    }
    /// Child process for support/stress-audio-ipc.py. Never uses the live bus.
    #[test]
    #[ignore = "spawned by the isolated IPC crash stress runner"]
    fn stress_child() {
        let prefix = std::env::var("EMIDI_IPC_STRESS_PREFIX").expect("isolated namespace required");
        assert!(prefix.starts_with("emidi_stress_"));
        let name = std::env::var("EMIDI_IPC_TEST_SERVICE").unwrap();
        assert!(name.starts_with("stress_"));
        let diagnostics = Diagnostics::new();
        diagnostics.record(serde_json::json!({"event":"process_start"}));
        let mut config = Config::default();
        config.global.prefix = FileName::new(prefix.as_bytes()).unwrap();
        let started = Instant::now();
        let node = NodeBuilder::new()
            .config(&config)
            .create::<ipc::Service>()
            .unwrap();
        diagnostics.record(serde_json::json!({"event":"node_created","elapsed_ms":started.elapsed().as_millis(),"config":format!("{:?}",node.config())}));
        if let Ok(gate) = std::env::var("EMIDI_IPC_STRESS_GATE") {
            diagnostics.record(serde_json::json!({"event":"waiting_gate"}));
            while !std::path::Path::new(&gate).exists() {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        let open = |bus: &str| {
            node.service_builder(&ServiceName::new(bus).unwrap())
                .publish_subscribe::<IpcPayload>()
                .max_publishers(16)
                .max_subscribers(16)
                .open_or_create()
        };
        diagnostics.record(serde_json::json!({"event":"opening","service":name}));
        let started = Instant::now();
        let opened = if std::env::var("EMIDI_IPC_STRESS_RECOVERY").as_deref() == Ok("1") {
            open_resilient(
                &name,
                open,
                || {
                    let result = node.try_cleanup_dead_nodes();
                    diagnostics.record(serde_json::json!({"event":"cleanup","cleaned":result.cleanups,"failed":result.failed_cleanups}));
                },
                &diagnostics,
            )
        } else {
            open(&name)
                .map(|service| (service, name.clone()))
                .map_err(|e| anyhow::anyhow!("{e:?}"))
        };
        let (service, selected) = match opened {
            Ok(value) => value,
            Err(error) => {
                diagnostics.record(serde_json::json!({"event":"open_failed","error":format!("{error:?}"),"elapsed_ms":started.elapsed().as_millis()}));
                panic!("{error:?}");
            }
        };
        let publisher = service.publisher_builder().create().unwrap();
        let subscriber = service.subscriber_builder().create().unwrap();
        diagnostics.record(serde_json::json!({"event":"connected","service":selected,"elapsed_ms":started.elapsed().as_millis()}));
        let duration = std::env::var("EMIDI_IPC_STRESS_HOLD_MS")
            .unwrap_or("300".into())
            .parse::<u64>()
            .unwrap();
        let deadline = Instant::now() + Duration::from_millis(duration);
        let payload = [42; 4096];
        let mut received = 0u64;
        while Instant::now() < deadline {
            publisher.send_copy(payload).unwrap();
            while subscriber.receive().unwrap().is_some() {
                received += 1;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        diagnostics.record(serde_json::json!({"event":"completed","received":received}));
        assert!(received > 0, "No IPC messages received");
    }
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
                    assert_eq!(song_count, crate::portable::embedded_songs().len());
                    return;
                }
            }
        }
        panic!("No compatible song-list reply from the audio player");
    }
}
