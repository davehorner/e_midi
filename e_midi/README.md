# e_midi - Interactive MIDI Player

## Session clock and application selections (develop)

With `network` or browser `web-network`, poll `player.session_clock()` for host time,
offset and round trip in milliseconds. It returns `None` until synchronized.
Native callers can convert a future host time to an Instant with
`player.session_deadline(host_ms)` for deadlines up to five seconds ahead.

A native host calls `player.publish_application(schema, value, lead_ms)?`.
Host and guests poll `player.take_application()` for a due selection. This is a
single retained value per session. New selections supersede pending ones and
the host repeats the latest revision once a second for recovery. Ignore unknown
schema IDs. Use a separate mechanism for triggers that must all fire.

After the selection becomes due, the host can attach a compact checkpoint with
`player.publish_snapshot(cue.revision, data)`. The payload is a Base64 string of
at most 3000 bytes. A false result means the selection changed, is still pending,
or the payload or session is invalid. Guests call `player.take_snapshot()` after
`take_application()` and use the returned sample time in host milliseconds
to advance running timelines. Paused positions stay fixed. Newer samples replace
older ones, including while a BLE adapter is busy. Hosts can publish changed
samples at the network loop cadence (about 10 ms). Pace updates for the link.
For scheduling, the host clock reports the highest RTT estimate among its ready
peers and zero when none are ready. A guest reports its own RTT to the host.

For native control events, use the current network status's `live` handle.
A host calls `live.publish(revision, data)` from its interaction handler. A
guest calls `live.listen(revision, callback)` to consume matching snapshots
on the session thread. The callback receives encoded data and estimated age
in host milliseconds. Return false for ordinary checkpoints. Keep handlers
short and avoid calls back into the session. Send a redundant event suffix
because the unsent slot is replaceable. `control_delivery_ms` reports the
largest active peer p90 from at most 32 recent deliveries per peer. Samples
expire after 30 seconds. Live updates and retained checkpoints have independent
pending slots. A busy link can coalesce updates within either slot.

Refresh `live.acknowledge(Some(token))` while prepared, at least once a second.
Pass `None` to withdraw. The host reports `application_ready` when all participating
ready peers agree. A relay includes its downstream participants and, once the
local app calls `acknowledge`, its own vote. Browser joins follow selections
without voting by default. Use `join_application_session(endpoint)` and
`acknowledge_application(token)` to vote once browser audio is ready.

Session IDs advertise support for application cues and feedback. Older hosts
receive the original audio readiness fields. Legacy clients do not vote.

## Synchronized LAN playback

Version 0.2.0 adds optional `network`, `zeroconf-discovery`, and `web-network` features for native and browser participants, late-join catch-up, alternating bars, score parts and group/unison arrangements. See [network setup and limitations](https://github.com/davehorner/e_midi/blob/master/support/NETWORK_PLAYBACK.md).

IPC uses iceoryx2 0.10.1 and a new versioned event bus; both peers must upgrade. Android automatic discovery requires the application-level zeroconf patch maintained in the Visible Dave viewer. Audio uses released CPAL 0.18.2 without a CPAL patch.

## Lightweight browser library

Use `e_midi` directly from a Rust WASM application:

```toml
e_midi = { version = "0.2.0", default-features = false, features = ["web"] }
```

`e_midi::portable::embedded_songs()` provides the 15 embedded MIDI files (three
Joplin pieces and twelve short effects). `parse_midi(bytes)` produces a merged
timeline with tempo changes, programs, overlapping notes, and sustain pedals.
This portable API also works on desktop without the `web` feature.

On WASM, keep an `e_midi::browser::Player` in your UI state. Call `select(index)`,
`toggle()` from a click/tap, `mute()`, and `change_volume(delta)`; call `poll()`
periodically to refresh `playing` and `status`. Audio starts only after a user
gesture and pauses when the page is hidden. One player per page is supported.

The browser backend uses Web Audio oscillators, 32 bounded voices and a 120 ms
scheduling window. It loads no SoundFont or sample bank; its simple synthesized
timbres differ from a full General MIDI synthesizer. Only the selected timeline
is decoded. Native MIDI output, CLI, TUI and IPC remain available through the
default `native` feature; disable default features for browser builds.

Validation: `cargo test -p e_midi --lib --no-default-features`,
`cargo check -p e_midi --lib --no-default-features --features web --target wasm32-unknown-unknown`,
and `node --test e_midi/tests/browser-audio.test.mjs`.

Embedded MIDI licensing is documented in [midi/README.MIDI.md](midi/README.MIDI.md).

## BLE clock transport

BLE APIs are available starting with `e_midi 0.3.1`; published `0.3.0` does not
include them. Enable `network` for native transports or `web-network` for the
browser player. Platform adapters and device-selection UI belong to the host.

Browser `Player::join_ble()` connects to an Android GATT host. BLE carries the
clock probes, scheduled starts, pause commands, song identities, and drift
updates; it does not need a LAN clock connection. Songs and companion files stay
embedded locally. The browser uses the same estimator and audio scheduler as
LAN sessions. Native hosts expose a reusable `PeerHost` through
`Player::peer_host()`; call `connect()` for each platform GATT channel. Every
`PeerTransport` has its own identity, queues, and lifetime, while timestamps come
from the same audio host monotonic clock. Native followers use
`Player::join_ble_transport()` with their platform adapter.

Compact probes/replies fit the minimum ATT MTU. Larger session packets are
framed separately, with bounded queues, identity checks and clock-loss shutdown.
The v2 adapters multiplex independent channels, including multiple applications
on one central device. Hosts cap logical clients at 64; actual physical capacity
depends on the Bluetooth hardware and operating system. Clock probes continue
independently of browser rendering. Browser logical leave/rejoin reuses the live
page's GATT session; each leave sends BYE
for its own channel. Timed-out operations release their cross-tab lock. Native
applications can expose an existing BLE link with `ble_bridge::BleBridge` and
optional trusted origins. Only pages served from localhost, 127.0.0.1 or
[::1] on Windows probe the HTTP loopback bridge and connect over a local
WebSocket. Public and LAN pages use Web Bluetooth directly. Local pages
expose shared device selection to the embedding UI. Each tab owns a
separate BLE channel; remote clock probes still travel over BLE. This avoids
Chrome's stale discovery state after the last BLE tab closes while native holds
the link. Windows-first, browser-first, reload, last-tab closure and multiple
browser clients were hardware-tested against an Android host in Visible Dave.
Firefox remains untested. The native
application must stay running to serve shared links. Without a bridge, Web Bluetooth
requires a supported Chrome/Edge browser on HTTPS or localhost and an explicit
device-selection gesture. Transport drift estimates do not measure acoustic
latency between physical speakers.

## Optional Pure Data playback

For native CLI playback through the system audio device, build with `pd-cli`:

```sh
cargo build -p e_midi --bin e_midi --features pd-cli
cargo run -p e_midi --features pd-cli -- list
cargo run -p e_midi --features pd-cli -- play 15 --duration 10 --meters
cargo run -p e_midi --features pd-cli -- play-file puredata/fuego-salsa.pd
```

`play-file` accepts MIDI and Pd files and resolves relative companion files next
to the patch. `--volume 0..100` and `--muted` control PCM output; `--meters`
prints stereo RMS/peak readings as `EMIDI_AUDIO` JSON lines. `--duration` limits
playback in seconds, including standalone patches without a finite timeline.
The TUI, IPC, dynamic playlists, and MIDI track/tempo overrides continue to use
the legacy MIDI-port player. Pd playback does not require a MIDI output port.

The local integration adds `pd`, an optional feature depending on `pd-runtime`.
The five Pd songs ship directly inside e_midi: The Entertainer II, Maple Leaf
Rag II, The Easy Winners II, Fuego en la esquina (salsa), and Brisa de medianoche
(bachata). There is no separate song-content crate. See [embedded Pd songs](pd/README.md)
for the authoring sources, generated assets, catalog API, and browser exporter.

With `pd`, `portable::embedded_songs()` returns 20 entries: the original 15 MIDI
and effects plus five Pd arrangements. Song selection automatically uses the
appropriate renderer; callers do not select a backend. e_midi schedules notes,
groups, shared deadlines, late joining, and drift correction. Pd supplies
instrument DSP. The arrangements have stereo meters and mute, with no count-in.

Native hosts enable `audio,pd`; browser hosts enable `web,pd` (or `web-network,pd`
for network playback). Hosts use the `pd-web-assets` feature and
`e_midi::pd::web_assets()` to serve the shared engine/runtime files directly, or
`e_midi::pd::write_web_assets(destination)` in their build script to stage the
shared runtime files. Patches, instruments, and scores are passed from e_midi's
embedded bytes directly to the AudioWorklet. The editor receives its embedded
manifest and asset bytes from the host, without song-file requests. No song
staging or separate asset binary is needed. Music and editor share one engine.

These changes are not yet published as a new e_midi release. The local consuming
workspace uses the published `pd-runtime 0.1.0` crate without a Pd path override.
The existing crates.io `0.2.0` release cannot be replaced. This source integration
is version `0.3.0` and depends on `pd-runtime 0.1.0` from crates.io. Visible Dave
uses this local e_midi source through its workspace override.

Pd source files live in [`puredata/`](puredata), beside [`midi/`](midi).
`portable::Song::filename`, `format()`, and `source_bytes()` expose each embedded
MIDI/Pd source; Pd entries retain their scheduling timeline in `bytes`. Native and browser
players also support `assign(AssignedSong::new(filename, bytes)?)` for local
`.mid`, `.midi`, or `.pd` content. Native `audio::Player::assign_file(path)` resolves
relative Pd abstractions beside the file. Browser callers provide companion
bytes in `AssignedSong::assets`. Assignment starts playback automatically.
Standalone Pd patches use pause, volume, mute, and meters without MIDI notes;
shared assignments use matching files embedded in `puredata/`, including all
companions recursively. Participants exchange identities and content hashes.
Standalone patches follow elapsed DSP time and catch up silently when joining
a playing host. See [Pd assignment details](pd/README.md#assigning-files).

e_midi is more than a simple midi player.  It currently supports .mid and .xml files.
MusicXML support is very alpha and if you're interested, PRs are welcome!

now includes .ogg and .mp3 embedding/playing via rodio.  mp4/webm embed but do not play yet.

## Features

### 🎵 Playback Modes
- **Single Song**: Play a specific track with optional looping
- **All Songs**: Play through your entire MIDI collection
- **Random Song**: Randomly select and play a track
- **Scan Mode**: Preview segments of songs with multiple scan patterns

### 🔄 Looping Options
- **Playlist Looping**: Continuously loop through all songs
- **Individual Song Looping**: Repeat single tracks indefinitely
- **User Control**: Press 'q' + Enter during playback to quit loops

### 🎛️ Advanced Features
- **Track Selection**: Choose specific MIDI tracks to play
- **BPM Override**: Override default tempo with custom BPM
- **Configurable Delays**: Set custom delays between songs (including zero delay)
- **Progress Reporting**: Real-time progress display with timestamps and percentages
- **Multiple Scan Modes**: Sequential, random start, and progressive scanning

### 🎯 Scan Mode Options
- **Sequential Scan**: Play segments from each song in order
- **Random Start Scan**: Begin each song segment at a random position
- **Progressive Scan**: Gradually increase segment duration for deeper exploration
- **Configurable Duration**: Set custom scan segment lengths (default: 30 seconds)


> **Additional Binary:**
>
> - **e_midi_demo01**: Windows-only demo for window focus, resize, and move event integration with e_grid IPC. Useful for testing advanced window event handling and IPC features. Source: `examples/demo_focus_resize_move.rs`.
>
> **To run:**
> ```cmd
> cargo run --bin e_midi_demo01
> ```
> or after building:
> ```cmd
> target\release\e_midi_demo01.exe
> ```
>
> ---
>
> **Running after install:**
>
> After installing with:
> ```cmd
> cargo install e_midi
> ```
> you can run the main player binary directly as `e_midi` from your terminal or command prompt.  `e_midi_demo01` is also installed and should be available for your use.
>
> **Note:** The default `e_midi` binary/lib includes the curated MIDI sound effects from the `midi` folder within the repository, embedded at build time. These static songs are always available, even if you run the binary outside the repository directory.

A feature-rich, interactive MIDI player written in Rust with advanced playback options, looping capabilities, and scan modes.

> - **e_midi_demo02**: Persistent IPC event listener demo. Launches e_midi to play song 0 with IPC enabled, then displays all incoming MIDI note events in real time. Remains running and will display events from any e_midi instance with IPC enabled. Useful for debugging and monitoring event flow. Source: `examples/e_midi_demo02.rs`.

> - **e_midi_ipc_player**: Designed to be controlled entirely via inter-process communication. Tt listens for IPC midi events and plays the notes with a changing random voice.  run `e_midi_demo02`, then start as many `e_midi_ipc_player` as you desire; they will all play the same song.

### Prerequisites
- Rust (latest stable version)
- A MIDI output device or software synthesizer
- MIDI files to play

### Building from Source
```bash
git clone https://github.com/davehorner/e_midi.git
cd e_midi
cargo build --release
```

### Running
```bash
cargo run
```

## Usage

### Interactive Menu
The application starts with an interactive configuration menu:

1. **Loop Configuration**: Choose playlist and/or individual song looping
2. **Delay Settings**: Configure pause duration between songs
3. **Playback Mode Selection**: Choose from 4 different playback modes

### Song Selection
The player maintains a unified song index where:
- **Static songs** (compiled-in from `midi/`) appear first (indexes 0-N)
- **Dynamic songs** (runtime-loaded) appear after static songs (indexes N+1 onwards)
- Song selection by index works seamlessly across both types
- Static songs provide guaranteed availability and optimal performance

### Track and BPM Selection
When playing songs, you can:
- **Track Selection**: Enter track numbers (e.g., "1,3,5") or press Enter for all tracks
- **BPM Override**: Enter a custom BPM or press Enter to use the MIDI's default tempo

### Example Session
```
🎵 MIDI Player Settings
═══════════════════════
🔄 Loop the entire playlist? (y/N): y
🔄 Loop individual songs? (y/N): n
⏱️  Delay between songs in seconds (default 2, 0 for no delay): 5

🎵 Choose an option:
1: Play a specific song
2: Play all songs
3: Play random song
4: Scan mode (play portions of songs)

Select option (1-4): 4

🔍 Scan Mode Options:
1: Sequential scan (play segments in order)
2: Random start scan (random positions)
3: Progressive scan (increasing duration)

Select scan type (1-3): 3
```

## Command Line Interface

### Overview
e_midi provides both interactive and command-line modes. The CLI allows for scripting, automation, and integration with other tools.

**Important**: Global options must come before the subcommand (e.g., `e_midi --delay-between-songs 5 play-random`), while subcommand-specific options come after the subcommand (e.g., `e_midi scan --mode 2 --duration 45`).

### Full Help Output
```
An interactive/CLI/library MIDI player with advanced playback options, looping, and scan modes.

Usage: e_midi.exe [OPTIONS] [COMMAND]

Commands:
  list           List all available songs
  play           Play a specific song
  play-all       Play all songs in sequence
  play-random    Play songs in random order
  scan           Scan mode - play portions of songs
  list-dynamic   List only dynamically loaded songs
  clear-dynamic  Clear all dynamically loaded songs
  interactive    Run in interactive mode (default)
  help           Print this message or the help of the given subcommand(s)

Options:
      --loop-playlist
          Loop the entire playlist continuously
      --loop-individual-songs
          Loop individual songs
      --delay-between-songs <DELAY_BETWEEN_SONGS>
          Delay between songs in seconds [default: 0]
      --scan-duration <SCAN_DURATION>
          Scan segment duration in seconds [default: 30]
      --scan-random-start
          Start scan segments at random positions
  -t, --tui
          Use TUI mode with split panels (menu + playback info)
      --add-song <ADD_SONGS>
          Add MIDI files to the dynamic playlist
      --scan-directory <SCAN_DIRECTORIES>
          Scan directories and add all MIDI files to the dynamic playlist
  -h, --help
          Print help
  -V, --version
          Print version
```

### Command Examples

#### Basic Playback
```bash
# List available songs
e_midi list

# Play song at index 5
e_midi play 5

# Play song 3 with custom tempo
e_midi play 3 --tempo 140

# Play specific tracks (1, 3, 5) from song 2
e_midi play 2 --tracks 1,3,5

# Play all songs in sequence
e_midi play-all

# Play songs in random order
e_midi play-random
```

#### Looping and Timing
```bash
# Loop the entire playlist
e_midi --loop-playlist play-all

# Loop individual songs with 5-second delays
e_midi --loop-individual-songs --delay-between-songs 5 play-all

# Play song 0 on loop
e_midi --loop-individual-songs play 0
```

#### Scan Mode
```bash
# Sequential scan with default 30-second segments
e_midi scan

# Random position scan with 45-second segments
e_midi scan --mode 2 --duration 45

# Progressive scan (increasing duration)
e_midi scan --mode 3

# Scan with random start positions
e_midi --scan-random-start scan
```

#### Dynamic Playlist Management
```bash
# Add individual MIDI files
e_midi --add-song song1.mid --add-song song2.mid list

# Scan directory for MIDI files
e_midi --scan-directory /path/to/midi/files list

# List only dynamically loaded songs
e_midi list-dynamic

# Clear all dynamic songs
e_midi clear-dynamic
```

#### TUI Mode
```bash
# Launch with Terminal User Interface
e_midi --tui

# TUI with pre-loaded dynamic songs
e_midi --tui --scan-directory /path/to/midi/files
```

### Subcommand Details

#### `play` Command
```
Play a specific song

Usage: e_midi.exe play [OPTIONS] <SONG_INDEX>

Arguments:
  <SONG_INDEX>  Song index to play

Options:
      --tracks <TRACKS>  Track numbers to play (comma-separated)
      --tempo <TEMPO>    Tempo in BPM
  -h, --help             Print help
```

#### `scan` Command
```
Scan mode - play portions of songs

Usage: e_midi.exe scan [OPTIONS]

Options:
      --mode <MODE>          Scan mode: 1=sequential, 2=random positions, 3=progressive [default: 1]
      --duration <DURATION>  Duration of each scan segment in seconds
  -h, --help                 Print help
```

### Integration Examples

#### Batch Processing
```bash
# Play all songs with logging and 1-second delays
e_midi --delay-between-songs 1 play-all > playback.log 2>&1

# Scan all songs for 10 seconds each
e_midi --scan-duration 10 scan --mode 1
```

#### Scripting
```bash
#!/bin/bash
# Play random songs for background music with 2-second delays
while true; do
    e_midi --delay-between-songs 2 play-random
    sleep 5
done
```

## Song Management

### Static vs Dynamic Songs
The e_midi player uses a hybrid approach for managing MIDI content:

#### Static Songs (Compiled-In)
- **Build-time Processing**: MIDI and MusicXML files (`.mid`, `.xml`, `.musicxml`) in the `midi/` directory are processed at compile time by `build.rs`
- **Embedded Data**: Song data is compiled directly into the executable for fast access
- **Index Priority**: Static songs appear first in the song index (positions 0-N)
- **Performance**: Zero I/O overhead during playback - all data is in memory
- **Use Case**: Core repertoire, frequently played songs, or embedded deployments

#### Dynamic Songs (Runtime Loading)
- **Runtime Discovery**: Additional MIDI files can be loaded at runtime from specified directories
- **Flexible Content**: Add new songs without recompilation
- **Index Continuation**: Dynamic songs appear after static songs in the index (positions N+1 onwards)
- **File I/O**: Loaded on-demand with minimal caching
- **Use Case**: Experimental content, large libraries, or user-provided files

The player seamlessly handles both types, with static songs providing guaranteed availability and performance, while dynamic songs offer flexibility for expanding the music library.

## Inter-Process Communication (IPC)

### iceoryx2 Integration
e_midi includes built-in IPC capabilities using the iceoryx2 framework for lock-free, zero-copy communication:

#### Communication Features
- **Real-time Events**: Playback status, song changes, progress updates
- **Remote Control**: Play, stop, pause, next/previous, tempo control via IPC
- **State Synchronization**: Song lists, playback state, window management
- **Grid Integration**: Future support for e_grid pattern-based control

#### Ecosystem Integration
- **e_grid**: Pattern-based MIDI triggering and sequencing
- **State Server**: Centralized state management across e_* applications
- **Multi-instance**: Multiple e_midi instances can coordinate playback
- **External Control**: Third-party applications can control playback via IPC

#### Event Types
- **MIDI Commands**: Play, stop, pause, resume, tempo changes
- **Status Updates**: Playback started/stopped, song changes, progress
- **System Events**: Heartbeats, shutdown coordination, state requests

The IPC system enables e_midi to function as both a standalone player and a component in larger musical ecosystems.

## Configuration

### Build-time Configuration
The application processes MIDI files at build time using `build.rs`. Place your MIDI files in the project directory and they will be automatically processed and embedded.

### Runtime Configuration
- **Loop Settings**: Configure at startup
- **Scan Duration**: Default 30 seconds, configurable per session
- **Delay Between Songs**: 0-∞ seconds, configurable
- **Track Selection**: Per-song basis during playback

## Technical Details

### Architecture
- **Build Script**: Processes MIDI files and generates Rust code at compile time
- **Event Timeline**: Converts MIDI events to a timeline-based playback system
- **Non-blocking Input**: Allows user interaction during playback
- **Accurate Timing**: Precise millisecond-level timing for faithful MIDI reproduction
- **IPC Layer**: iceoryx2-based inter-process communication for ecosystem integration
- **Hybrid Storage**: Compile-time embedded songs + runtime dynamic loading

### MIDI Processing
- Supports standard MIDI files (SMF)
- Handles multiple tracks and channels
- Preserves original timing and velocity information
- Automatic tempo calculation and BPM override support

### Dependencies
- `midir`: MIDI I/O operations
- `midly`: MIDI file parsing
- `rimd`: Additional MIDI utilities
- `ansi_term`: Terminal color output
- `iceoryx2`: Lock-free inter-process communication
- `ratatui`: Terminal user interface framework
- `crossterm`: Cross-platform terminal manipulation

## Troubleshooting

### No MIDI Output
Ensure you have a MIDI output device available:
- **Windows**: Built-in software synthesizer or external MIDI device
- **macOS**: Built-in audio or external MIDI interface
- **Linux**: ALSA, JACK, or PulseAudio MIDI support

### Build Issues
If you encounter build errors:
1. Ensure all MIDI files are valid
2. Check that dependencies are up to date: `cargo update`
3. Clean and rebuild: `cargo clean && cargo build`

### Playback Issues
- **No sound**: Verify MIDI output device and volume settings
- **Timing issues**: Check system audio latency settings
- **Crash during playback**: Ensure MIDI files are not corrupted

## License

This project is licensed under the MIT License - see the [LICENSE](LICENSE) file for details.

## Acknowledgments

- Built with the excellent Rust MIDI ecosystem
- Inspired by classic MIDI sequencers and players
- Thanks to the Rust community for amazing crates and documentation

## Free/Public Domain MIDI Sound Effects

The midi folder contains a curated set of short, expressive MIDI sound effects (e.g., success, error, alert, coin, powerup) created by David Horner with the assistance of ChatGPT. All files listed in README.MIDI.md are released into the public domain under [CC0 1.0 Universal](https://creativecommons.org/publicdomain/zero/1.0/). You may use, modify, and distribute these files freely, even for commercial purposes, without attribution.

The `midi` folder supports both MIDI (`.mid`) and MusicXML (`.xml`, `.musicxml`) files for static, compiled-in songs.

For details and a full index of available sounds, see [README.MIDI.md](midi/README.MIDI.md).


## Changelog

### v0.1.8
- Added initial integration with [`tidalcycles-rs`](https://github.com/davehorner/e_midi/tree/develop/tidalcycles-rs) for pattern-based MIDI sequencing and experimental live coding support. This enables advanced rhythmic and melodic pattern playback alongside standard MIDI features.

### v0.1.7
- Added `e_midi_demo02` and `e_midi_ipc_player` binaries for IPC event monitoring and playback

### v0.1.0 (Current)
- Initial release with comprehensive MIDI playback capabilities
- **Complete CLI interface** with all interactive features
- **Interactive Menu Mode** with configuration options
- **Terminal User Interface (TUI)** mode with --tui flag
- **Multiple Playback Modes**: Single song, all songs, random, and scan modes
- **Advanced Scan Modes**: Sequential, random start, and progressive scanning
- **Looping Support**: Playlist and individual song looping with user control
- **Track Selection**: Choose specific MIDI tracks to play
- **BPM Override**: Custom tempo control with real-time adjustment
- **Dynamic Playlist Management**: --add-song and --scan-directory options
- **Static vs Dynamic Songs**: Compile-time embedded + runtime loading
- **Configurable Delays**: Custom timing between songs (including zero delay)
- **Progress Reporting**: Real-time progress with timestamps and percentages
- **Inter-process Communication (IPC)**: iceoryx2-based ecosystem integration
- **Cross-platform MIDI Support**: Windows, macOS, and Linux compatibility

## Desktop and Android PCM playback

```toml
# Desktop with e_midi_shared 0.2.0 / iceoryx2 0.10.1 JSON IPC:
e_midi = { version = "0.2.0", default-features = false, features = ["audio-ipc"] }
# Android 8+ with AAudio (omit desktop shared-memory IPC):
# e_midi = { version = "0.2.0", default-features = false, features = ["audio"] }
```

`e_midi::audio::Player` provides selection, toggle, mute, volume and poll methods,
matching the browser player. CPAL outputs at most 32 synthesized voices from the
embedded portable catalog. No sample bank or external MIDI device is needed.
The device opens only on Play. Pause suspends the stream and preserves position.
`pause_handle()` provides weak `pause()` and `is_playing()` access for lifecycle
or media-service callbacks. Background playback policy belongs to the host app.
The original default `native` MIDI-device/CLI API remains available.

With `audio-ipc`, call `enable_ipc()` for the versioned `e_midi_events_v010` JSON service.
Play, pause/resume, stop, next/previous and song-list requests reuse the existing
`e_midi_shared::ipc::Event` types and `[u8; 4096]` payload. Incoming zero padding
is accepted; replies use whitespace padding for whole-buffer JSON subscribers.
State/progress and JSON note events use the same bus. This is the JSON event
protocol. The older typed `MidiNoteEvent` stream has an incompatible payload type
and must use a separate service; do not mix these protocols.
`enable_ipc_named()` provides isolated sessions.

`cargo test -p e_midi --lib --no-default-features --features audio-ipc` includes a
real separate-process interoperability test. The ignored child test is launched
by the parent automatically. On Windows the test needs access to system IPC files.

## Gentle network drift correction

Followers use fresh same-session host progress reports to adjust the musical transport clock without seeking, restarting sustained voices, or changing oscillator pitch. A five-report median (at least three samples) filters isolated timing spikes; errors within 2 ms are left alone. Correction is limited to +/-0.2%, with rate changes limited to 0.1 percentage points per second. Errors above 250 ms are reported but are not automatically sought away.

Correction returns gradually to normal speed after two seconds without usable observations and resets for new transport commands, pauses, or leaving the session. Hosts and ordinary local playback remain at normal speed. Browser correction updates future note timing and group gates while preserving already queued audio; group-gain updates retain short fades. These bounds and simulated clock-skew convergence are tested, but software telemetry does not establish acoustic alignment across physical devices.

## BLE to LAN relay

On a native BLE follower, `Player::start_network(Options::host())` now starts a
LAN relay without leaving BLE or restarting playback. The original BLE host
remains the clock and playback authority. LAN and browser guests use the relay's
TCP / tokenized WebSocket pairing address, receive late-join song snapshots,
and send playback requests upstream. `network_status().relay` distinguishes a
relay from an independent host; `host` stays false because this player follows
BLE. Leaving the session closes both links.

The relay translates upstream deadlines into its own monotonic clock, retains
song identity and position across pauses, and stops answering clock probes when
BLE synchronization is lost. Guests pause on clock timeout. Existing catalog,
content hash, group arrangement, volume and mute behavior still applies. Browser
guests require the usual trusted origin and browser audio activation.

If local audio IPC reports `PublishSubscribeOpenError(HangsInCreation)`, startup
now asks iceoryx2 to clean up dead nodes and retries. An unrecoverable incomplete
service uses the shared `<service>_recovery_v1` through `_recovery_v4` buses, shown in IPC status. This
never force-deletes a service another process may use. Older IPC clients on the
original bus need upgrading or must explicitly use the recovery service name;
this does not affect BLE or LAN playback.

IPC startup writes JSONL diagnostics to the temporary directory (`e_midi-ipc-<pid>-<timestamp>.jsonl`). Set `EMIDI_IPC_DIAGNOSTICS` to choose a file. Reports include open timings/errors, node identity/configuration, visible nodes before cleanup, cleanup counts, PID and timestamps. Capture iceoryx2 trace output too when reproducing a hang; preserve the original resources for investigation.
