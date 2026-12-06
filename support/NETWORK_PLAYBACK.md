# Networked e_midi playback exploration

Goal: a desktop and an Android phone on the same LAN play locally synthesized
embedded songs together. This is a proposed experiment, not implemented network
playback in the viewer yet. No MRI data needs to cross the network.

## Transport and compatibility

The current audio player exposes the e_midi_shared 0.1.6 JSON event protocol over
iceoryx2 0.7. Keep that interface stable while testing a coordinated migration.
The latest published iceoryx2 inspected on 2026-12-06 was 0.10.1. Its upstream
Android MVP supports local/local_threadsafe services; ipc/ipc_threadsafe still
need sandbox work, and Android shm_open/shm_unlink return ENOSYS.

Upstream supplies a Zenoh link tunnel. Its Link service parameter is generic;
the CLI uses ipc::Service. Investigate embedding Link<local_threadsafe::Service,
Tunnel<ZenohCarrier>> inside the Android app so the network experiment can use
an in-process bus. Verify this on devices before claiming Android network support.
Do not assume iceoryx2 0.7 and 0.10 peers interoperate without a migration or bridge.

## First experiment

- Use a dedicated, explicitly joined music session on the PC and phone.
- Exchange song identifier plus content hash, sequence number, tempo, transport
  state, and a scheduled start time. Each device renders MIDI locally.
- Estimate clock offset and network round-trip time, schedule starts ahead, and
  measure audio-output latency. Transport reliability alone does not align sound.
- Exercise pause/resume, song changes, late joins, duplicates, disconnect/rejoin,
  Android background/foreground transitions, and one minute of drift.
- Keep the network feature optional. Measure APK/binary size, CPU, memory and
  battery cost before enabling it in the viewer by default.

## Upstream contribution candidate

A small embedded Android local_threadsafe + Zenoh example, a reproducible NDK
build check, and a two-host command/response test would target this use case.
A full Android cross-process shared-memory backend is a larger, separate port.
Upstream requires an issue and an Eclipse Contributor Agreement before contribution.
No issue or PR has been posted by this work.

Sources:
- https://github.com/eclipse-iceoryx/iceoryx2/blob/main/doc/development-setup/android.md
- https://github.com/eclipse-iceoryx/iceoryx2/blob/main/iceoryx2-cli/README.md
- https://github.com/eclipse-iceoryx/iceoryx2/blob/main/CONTRIBUTING.md
