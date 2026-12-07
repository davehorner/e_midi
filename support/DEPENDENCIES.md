# Dependency updates

Audit the workspace with `cargo upgrade --incompatible allow --dry-run --verbose`, then update coherent groups and validate each API migration. Cargo upgrade respects the package rust-version; newer GStreamer/GLib releases beyond that requirement are not selected. Resolve compatible transitive updates with `cargo update` and commit Cargo.lock with the source changes.

## 2026-12-07 update

- Audio: CPAL 0.18.2 from crates.io, Rodio 0.23 and Midir 0.11.2. No CPAL patch.
- Native UI/random: Ratatui 0.30 and Rand 0.10.
- Network/crypto: Tungstenite 0.30, Getrandom 0.4 and SHA-2 0.11. Song identifiers remain lowercase 64-character SHA-256 hex; a known digest regression protects interoperability.
- MusicXML: Quick-XML 0.42 with UTF-8 metadata/virtual-instrument regression coverage.
- Optional media: GStreamer/player 0.24.5 and GLib 0.21.5, within the declared Rust-version limit; optional backend compilation is covered by Linux CI.
- TidalCycles: Dirs 7, Sysinfo 0.40 and ZIP 9, including fallible initialization/name API migrations.
- Compatible direct/transitive updates applied across the workspace. iceoryx2 0.10.1, Zenoh 1.10.2 and zeroconf 0.18.0 remain explicitly pinned.

Validation includes default workspace tests/Clippy, audio/IPC/network tests, browser tests, WASM and Android compilation, optional media compilation and package verification. Live desktop/phone playback with CPAL 0.18.2 and no CPAL patch sounded aligned to the user; 14 audible telemetry samples ranged from -17.4 to +5.4 ms estimated drift (median +1.1 ms). This is software timing, not acoustic calibration.
