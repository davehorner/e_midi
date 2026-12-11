# Embedded Pd songs

These five arrangements ship directly inside e_midi behind its optional `pd`
feature: The Entertainer II, Maple Leaf Rag II, The Easy Winners II, Fuego en la
esquina (salsa), and Brisa de medianoche (bachata).

The sibling [`puredata/`](../puredata) folder contains the canonical `.pd`
entry patches, supporting abstractions, scores, metadata, matching MIDI
transport timelines, and original source notices. It sits beside `midi/`.
`editor/` contains the generated host-injected song catalog and asset
pack. `src/pd/songs.rs` embeds the generated content; the public API remains
`e_midi::pd::{SONGS, ASSETS, catalog, EDITOR_EXAMPLES, EDITOR_MANIFEST, EDITOR_ASSETS}`.

The gpui-pd workspace regenerates these files with `python scripts/package-emidi-pd.py`.
There is no dependency on a separate song-content crate. Pd provides instrument
DSP while e_midi schedules notes, groups, shared starts, and late joining.
Each arrangement has stereo RMS/peak meters and mute, with no count-in.

Native CLI: `cargo run -p e_midi --features pd-cli -- list`, then
`cargo run -p e_midi --features pd-cli -- play 15 --duration 10 --meters`.
Use `play-file puredata/fuego-salsa.pd` for a file assignment with relative
companions. See the [CLI options](../README.md#optional-pure-data-playback).

Enable `pd-web-assets` when the host needs the embedded browser files. It implies
`pd` and exposes the shared runtime engine, loader, worklets, and notices:

```rust,no_run
for (path, bytes) in e_midi::pd::web_assets() {
    // Register these bytes with your HTTP/static asset host.
}
// Or stage the runtime files from the application's build script:
e_midi::pd::write_web_assets("static")?;
# Ok::<(), std::io::Error>(())
```

Paths are rooted at the app URL under `pd-runtime/`. The engine is separate from
the main UI WASM and shared by music and the editor. Song patches, instruments,
and scores are embedded directly in e_midi and passed to the AudioWorklet without
song-file requests. The editor receives `EDITOR_MANIFEST` and `EDITOR_ASSETS`
directly through its host API. Neither `pd-runtime/songs/` nor `pd-songs/` is
staged. Visible Dave's build stages only the shared runtime files. No separate
Pd asset executable is required.

## Assigning files

Both `audio::Player` and `browser::Player` accept an `AssignedSong` and choose
MIDI synthesis or Pd from the filename extension:

```rust,ignore
let song = e_midi::portable::AssignedSong::new("my-patch.pd", patch_bytes)?;
player.assign(song)?; // loads and starts playback; no backend selector
```

Native audio hosts can use `player.assign_file(path)`; relative abstractions and
samples resolve beside the file. Browser hosts supply sibling bytes in
`song.assets`. `.mid`, `.midi`, and `.pd` are supported, including mixed-case
extensions. Assigning an unchanged bundled `.pd` entry retains its timeline
and companion instruments automatically. Standalone patches run until paused; volume, mute, and meters use
the same output path as MIDI. Shared assignments must match a file embedded in
`puredata/` (or `midi/`) on every participant. e_midi sends its identity and
content hash, rather than transferring patch files. Embedded companions are
available automatically, including binary samples and files in subfolders.
Standalone Pd patches follow elapsed transport time; a late join replays DSP
silently until it catches up. Deterministic patches can reproduce the same state;
external input and unseeded randomness can produce different audio.

## Assignment regression checks

`puredata/sync-test/clocked-tone.pd` needs its sibling `voice.pd` and `gain.wav`
to produce audio. It exercises nested relative paths, actual binary sample
loading, and deterministic elapsed DSP time without a MIDI timeline.

From the gpui-pd workspace:

```powershell
node scripts/test-pd-demo.mjs
python scripts/test-assigned-pd-android.py --serial DEVICE --shared
python scripts/test-android-pd.py --serial DEVICE --assign --output target/assigned-pd-android-all.json
cargo run --manifest-path vendor/1-visible-dave/vendor/e-midi/Cargo.toml -p e_midi --no-default-features --features pd,network --example assigned_pd_songs -- target/assigned-pd-desktop-all.json
./scripts/build-assignment-audit.ps1
```

The browser regression runs real Pd WASM DSP with a simulated audio graph;
it checks shared deadlines, silent late-join replay, DSP/transport alignment,
pause, volume, mute, and the absence of song HTTP requests. The Android check
uses the debug APK's diagnostic intents and real device output meters; its
shared mode needs an already joined desktop host. Native unit tests compare
the deterministic patch's PCM after a late join and assign all five arrangements.
Network drift telemetry measures transport alignment; it does not measure
the acoustic delay of each device's speakers.

The desktop `assigned_pd_songs` example uses the actual CPAL device and the
public assignment API for every embedded arrangement. Android's `--assign`
mode does the same through diagnostic intents in the debug APK. The standalone
browser audit builds Rust `browser::Player.assign` into WASM, embeds the same
song bytes, and uses a real AudioContext/AudioWorklet. Serve
`target/assignment-audit/` on localhost and click **Run all assignments**.
It checks all five songs, automatic companions, stereo RMS/peak, mute, zero
volume, pause/resume, no song HTTP requests, and one shared engine fetch.
These device checks exercise playback and controls at the start of each song;
the separate DSP regression renders full arrangements to completion.
