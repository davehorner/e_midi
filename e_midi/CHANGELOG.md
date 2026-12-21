# Changelog

## [Unreleased]

## [0.5.4](https://github.com/davehorner/e_midi/compare/e_midi-v0.5.3...e_midi-v0.5.4) - 2026-12-21

### Other

- Pass rustfmt and clean up Windows demo Clippy warnings

## [0.5.2](https://github.com/davehorner/e_midi/compare/e_midi-v0.5.1...e_midi-v0.5.2) - 2026-12-20

### Changed

- Restrict desktop BLE discovery to pages served from localhost, 127.0.0.1 or [::1]. Public and LAN pages now open Web Bluetooth directly without probing loopback ports.

## [0.5.1](https://github.com/davehorner/e_midi/compare/e_midi-v0.5.0...e_midi-v0.5.1) - 2026-12-20

### Added

- Forward bounded viewer input from native and browser followers to the host, discarding duplicates and expiring stale events independently of playback requests.

## [0.5.0](https://github.com/davehorner/e_midi/compare/e_midi-v0.4.0...e_midi-v0.5.0) - 2026-12-20

### Other

- Format BLE clock expiry check for release validation
- Recover stale BLE clocks and release failed browser links for reconnect
- Keep web-network warning-free under strict WASM Clippy
- Share session time and application cues with compatible readiness and independent checkpoints

## [0.4.0](https://github.com/davehorner/e_midi/compare/e_midi-v0.3.1...e_midi-v0.4.0) - 2026-12-12

### Added

- relay native BLE sessions to LAN with bounded IPC recovery

### Added

- Relay an existing native BLE clock session to LAN and browser guests without restarting playback.
- Record structured IPC startup diagnostics and try bounded recovery buses after stale creation failures.

## [0.3.1](https://github.com/davehorner/e_midi/compare/e_midi-v0.3.0...e_midi-v0.3.1) - 2026-12-11

### Added

- add multi-client BLE clock transport and desktop bridge

### Other

- wait for BLE readiness and always close test channels
- exercise BLE transport with and without Pd

### Added

- Platform-independent BLE host/follower transports with independent client
  channels, compact clock probes and scheduled playback controls.
- Browser BLE transport with bounded GATT operations, background clock probes
  and channel-safe disconnect handling.
- Native loopback bridge and browser device selection bindings to share an
  existing Windows BLE link across reloads and multiple browser tabs.

### Fixed

- Preserve active browser BLE channels when a native player disconnects.
- Isolate slow bridge clients and reject foreign-channel writes.
- Keep joined browser audio running when its document is hidden.

## [0.3.0] - 2026-12-11

### Added

- Optional Pure Data playback through the versioned `pd-runtime` dependency.
- Five embedded Pd arrangements and their companion files under `puredata/`:
  Salsa, Bachata, The Entertainer II, Maple Leaf Rag II, and The Easy Winners II.
- `AssignedSong` playback for MIDI and Pd with automatic renderer selection,
  companion files, stereo meters, volume, mute, and shared transport.
- Direct embedded song delivery to the AudioWorklet and a shared browser engine.
- Deterministic standalone Pd late joining with silent DSP catch-up.

- Native `pd-cli` playback, file assignment with relative companions, timed
  playback, stereo JSON meters, volume, and mute without a MIDI output port.

### Changed

- Shared Pd assignments identify matching embedded content on every participant;
  sessions exchange identities and hashes rather than uploading song files.
- Hosting preserves the active transport; pairing and connection state remain
  available while the application is running.

### Compatibility

- Without `pd`, the original MIDI catalog and renderer remain available.
- Enabling `pd` adds five arrangements to the embedded catalog. Native Pd
  builds require a C compiler and Rust 1.100 through `pd-runtime`.


All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.2.0] - 2026-12-07

### Added

- Synchronized native and browser LAN playback, score-derived bars, parts, group arrangements, and late-join catch-up.
- Optional Zenoh networking and zeroconf discovery. Android NSD support requires the consumer-side zeroconf patch documented in support/NETWORK_PLAYBACK.md.

### Changed

- Upgrade released CPAL to 0.18.2 (upstream Android timing fix), Rodio to 0.23, Midir to 0.11.2, and refresh direct dependencies within the declared Rust-version limit.

- Upgrade iceoryx2 to 0.10.1 and isolate the incompatible JSON event bus as `e_midi_events_v010`. Both IPC peers must upgrade.

### Fixed

- Windows delayed WebSocket handshakes and padded IPC payload decoding.

## [0.1.15](https://github.com/davehorner/e_midi/compare/e_midi-v0.1.14...e_midi-v0.1.15) - 2026-12-06

### Added

- Lightweight `audio` feature for desktop and Android PCM playback through CPAL.
- Song selection, play/pause, mute, volume, bounded synthesis, and weak transport handle.
- `audio-ipc` for the e_midi_shared 0.1.6 / iceoryx2 0.7 JSON event bus.
- Separate-process interoperability and offline synthesis tests.

### Fixed

- Checked division in native tempo and TUI progress handling for current Clippy.

## [0.1.14](https://github.com/davehorner/e_midi/compare/e_midi-v0.1.13...e_midi-v0.1.14) - 2026-12-06

### Added

- Portable library API for the 15 embedded MIDI songs and merged playback timelines.
- Opt-in `web` feature with a lightweight Web Audio player for Rust WASM viewers.
- Song selection, play/pause with resume, mute, volume, and background-tab pause.
- Bounded 32-voice synthesis, a short scheduling window, and rapid-tap protection.

### Changed

- Native MIDI output, CLI, TUI, and IPC are grouped under the default `native` feature.
- Browser consumers can disable default features to avoid native audio and IPC dependencies.

## [0.1.13](https://github.com/davehorner/e_midi/compare/e_midi-v0.1.12...e_midi-v0.1.13) - 2025-10-26

### Added

- *(tidalcycles-rs)* add SuperDirt installer + harden Tidal boot

## [0.1.12](https://github.com/davehorner/e_midi/compare/e_midi-v0.1.11...e_midi-v0.1.12) - 2025-10-25

### Other

- update deps

## [0.1.11](https://github.com/davehorner/e_midi/compare/e_midi-v0.1.10...e_midi-v0.1.11) - 2025-07-10

### Fixed

- *(dynamic)* all tracks selected; scan-directory is recursive now.

## [0.1.10](https://github.com/davehorner/e_midi/compare/e_midi-v0.1.9...e_midi-v0.1.10) - 2025-06-29

### Other

- update Cargo.lock dependencies

## [0.1.9](https://github.com/davehorner/e_midi/compare/e_midi-v0.1.8...e_midi-v0.1.9) - 2025-06-29

### Added

- *(sc3-plugins)* support for automated sc3-plugin installation and

## [0.1.8](https://github.com/davehorner/e_midi/compare/e_midi-v0.1.7...e_midi-v0.1.8) - 2025-06-28

### Added

- Added initial integration with [`tidalcycles-rs`](https://github.com/davehorner/e_midi/tree/develop/tidalcycles-rs) for pattern-based MIDI sequencing and experimental live coding support. This enables advanced rhythmic and melodic pattern playback alongside standard MIDI features.

## [0.1.7](https://github.com/davehorner/e_midi/compare/e_midi-v0.1.6...e_midi-v0.1.7) - 2025-06-27

### Added

- *(ipc)* add full zero-copy MIDI event IPC system using iceoryx2

## [0.1.6](https://github.com/davehorner/e_midi/compare/e_midi-v0.1.5...e_midi-v0.1.6) - 2025-06-26

### Added

- Add duration calculation and audio file support

## [0.1.5](https://github.com/davehorner/e_midi/compare/e_midi-v0.1.4...e_midi-v0.1.5) - 2025-06-26

### Added

- *(e_midi)* add embedded audio/video Ogg,Mp3,Mp4,Webm  support to song player

## [0.1.4](https://github.com/davehorner/e_midi/compare/v0.1.3...v0.1.4) - 2025-06-26

### Added

- *(musicxml)* multi-track improvements, add MusicXML support and shared song embedding logic

### Other

- update dependencies in Cargo.toml and Cargo.lock to latest versions

## [0.1.3](https://github.com/davehorner/e_midi/compare/v0.1.2...v0.1.3) - 2025-06-24

### Added

- *(midi)* add resume-aware background playback and lock-free queue integration

### Other

- play_resune and new player.get_command_sender() midi_sender.send(e_midi::MidiCommand::PlaySongResumeAware
- song_resume

## [0.1.2](https://github.com/davehorner/e_midi/compare/v0.1.1...v0.1.2) - 2025-06-22

### Added

- *(demo)* add Windows-only focus/resize/move demo and new MIDI track

## [0.1.1](https://github.com/davehorner/e_midi/compare/v0.1.0...v0.1.1) - 2025-06-22

### Added

- *(integration)* add e_grid dependency and window focus MIDI playback

### Planned
- **Export Functionality**: Save processed MIDI data to files
- **Plugin System**: Support for audio effects and filters
- **MIDI Recording**: Record and save MIDI input
- **GUI Interface**: Optional graphical user interface
- **Network Streaming**: Stream MIDI over network protocols
- **Multi-file Support**: Process multiple MIDI files simultaneously

## [0.1.0] - 2025-06-19

### Added
- **Comprehensive Scan Modes**: Sequential, random start, and progressive scanning
- **Advanced Looping**: Both playlist and individual song looping with user control
- **Interactive Settings Menu**: Configure loop and delay settings at startup
- **Progress Reporting**: Real-time progress display with timestamps and percentages
- **Configurable Delays**: Set custom delays between songs (including zero delay)
- **Enhanced Track Selection**: Improved default handling for track and BPM selection
- **Duration Calculation**: Accurate song duration calculation and formatting
- **User Control**: Press 'q' + Enter to quit loops during playback

### Fixed
- **Timing Calculation Bug**: Fixed ms_per_tick truncation for high ticks_per_q values
- **Track Mapping**: Corrected track selection and mapping logic
- **Default Handling**: Proper defaults for empty track and BPM input

### Changed
- **Menu System**: Restructured main menu with clearer options
- **Code Organization**: Refactored playback functions to use LoopConfig
- **User Interface**: Improved prompts and progress indicators
- **Error Handling**: Enhanced error messages and input validation

### Removed
- **Unused Code**: Cleaned up legacy code and compiler warnings
- **Debug Output**: Removed excessive debug printing

### Added
- **Basic MIDI Playback**: Core functionality for playing MIDI files
- **Track Selection**: Choose specific MIDI tracks to play
- **Random Playback**: Random song selection mode
- **BPM Override**: Override default tempo with custom BPM
- **Build-time Processing**: Automatic MIDI file processing and code generation
- **Cross-platform Support**: Works on Windows, macOS, and Linux

### Technical Details
- Uses `midir` for MIDI I/O operations
- Uses `midly` and `rimd` for MIDI file parsing
- Implements timeline-based playback system
- Supports standard MIDI files (SMF)
