# LAN music and alternating bars

The e_midi library provides synthesis and synchronization for native and browser clients. This repository uses upstream crates.io dependencies. Desktop automatic discovery uses zeroconf 0.18.0; Android builds use `network` with an explicit host endpoint unless the consuming app applies the patches described below.

The viewer supplies Host LAN / Join LAN controls. Its desktop/phone live tests used application-level Android dependency patches; those results do not establish upstream Android discovery or timing support.

Wait for one ready guest, choose a song on the host, then use:

- Play together: schedule both devices from the beginning of the selected song.
- Trade bars: restart together, with host audible in bars 1, 3, 5 and guest in
  bars 2, 4, 6. Exactly one ready guest is required for this mode.
- Perform groups: use the chosen score parts in an A call → B response → All
  cycle. Each group can contain multiple devices.
- Pause together: schedule a shared pause two seconds ahead.
- Leave LAN: stop the session; already playing local audio can continue.

While joined, the main transport button becomes **Restart together** / **Pause
together**. Followers request those actions from the host; they cannot start an
independent local song with this button. Mute, volume and octave remain local.
Clock readiness means the device can accept a shared command. If the host already
has a shared song loaded, a newly ready participant automatically receives a
targeted catch-up snapshot: song hash, existing sequence, projected score position,
paused/playing state and the active arrangement. It starts at that position after
the two-second scheduling buffer; everyone already playing continues unchanged.
The badge shows catch-up while waiting for that deadline. Sustained notes are
restored, expired notes are skipped, and group turns use absolute score bars.
A paused or finished host is joined silently at its current position. Pending
host transitions settle before a snapshot is sent. Restart together still starts
a new shared performance from zero; shared resume from pause is not implemented.

Both devices synthesize the same score continuously. Trade bars gates their
PCM output with 3 ms ramps at measure boundaries, preserving notes sustained
across a handoff. Measures come from MIDI ticks, tempo and time-signature changes;
files without a signature use MIDI's default 4/4. Tick zero is the first downbeat;
an unmarked anacrusis cannot be inferred from notation absent from the MIDI.

Only small song hashes, transport commands and clock/position measurements cross
the LAN. Audio and DICOM data stay local. Network transport is TCP-only Zenoh
1.10.2 and starts only after Host/Join. This prototype is for a trusted LAN and
does not authenticate hosts. WASM does not enable native network dependencies.
Android preserves the process-wide player and foreground music service on Home.

## Browser participants

Start a native Host LAN / Join LAN session first. On a native participant,
choose **Copy browser join link** and open it in the WASM viewer. Tap **Join
groups** to unlock browser audio, choose **Next group A/B**, and wait until
the host counts the browser as ready. If the host is already playing, joining automatically catches up to its
current performance without another start command. Multiple browsers and native
devices may share a group. **Connection…**
allows pasting a different paired link; **Leave groups** disconnects.

Ready WASM participants also have **Play together**, **Trade bars**, **Perform
groups**, and **Pause together**. These send requests to the native host; only
the host assigns the sequence number and common two-second start deadline.
The browser displays acceptance or the reason for rejection. Its cue-length
and A/B part controls describe the next requested arrangement. Choosing a song
while joined changes the next request without disconnecting from the group.
Requests require a ready participant, are deduplicated and rate limited, and
use the same validation as the host's buttons. Trade bars still requires exactly
one ready guest; for three or more players use group arrangements.

The e_midi library bridges native Zenoh to WebSocket on port 7448 (session port
plus one). The copied endpoint uses loopback for a browser on that same machine;
for another machine, substitute that native participant's LAN IP. Browser
discovery does not use mDNS. The random pairing token stays in the page URL
fragment, so it is not sent to the website server. Keep paired links private.
The gateway checks the token and allows the public viewer origin plus local
development origins. Browser local-network access rules still apply; deployments
that block plain LAN WebSocket need a trusted `wss://` gateway.

For local automated tests, set `EMIDI_BROWSER_ENDPOINT_FILE` on the native process
to a private file path. The gateway writes its paired endpoint there, allowing a
runner to connect without clipboard steps. The token remains absent from telemetry.

WASM uses the shared Rust song hashes, clock exchange, arrangements and part
selection through e_midi's `web-network` feature. Web Audio schedules the common
deadline and 3 ms group ramps locally with at most 32 voices. Hidden or interrupted
browser audio leaves the session; return to the tab and join again, then restart
if no shared song is loaded yet. Rejoining an ongoing song automatically seeks
into its current performance after clock synchronization.
Native Android can continue in the background; browsers cannot promise that.

## Actual score parts and group arrangements

The bundled Joplin MIDI files contain two note-bearing tracks plus a control
track. They have no lyrics, markers or labeled verse/chorus sections.

| Song | Upper part | Lower part | Meter | Quarter-note tempo |
| --- | --- | --- | --- | --- |
| The Entertainer | up: — 1,394 notes, MIDI channel 1 | down: — 1,227 notes, channel 2 | 2/4 | 72 BPM |
| Maple Leaf Rag | up: — 1,193 notes, channel 1 | down: — 1,373 notes, channel 2 | 2/4 | 120 BPM |
| The Easy Winners | up:VA — 1,271 notes, channel 1 | down: — 1,253 notes, channel 2 | 2/4 | 60 BPM |

e_midi preserves the original track ID on every note and exposes part names,
channels, programs, note counts and key ranges through Timeline.parts. A group
can perform the full score or one actual part. Default parts for both groups
are Full score: their shared cue is unison. Choose up: for A and down: for B to
hear separate parts combine as an ensemble in the All cue.

Choose Next group A/B on each device before starting. The host shows ready
counts for each group and needs at least one player in each arrangement group.
Additional devices can join either group; this is not a per-device round robin.
Group membership and part changes apply on the next Perform groups start, not
halfway through a current cue. The cue-length button cycles 1, 2, 4 or 8 bars;
the default is 4. These are explicit arrangements of the score, not inferred
compositional sections. The library Arrangement API supports up to eight groups
and custom multi-group cues; the viewer currently exposes two groups, A and B.

All instruments continue their timeline and voice envelopes during silent cues.
Part filtering happens before mixing, and cue ramps occur only when a group
enters or leaves, preserving sustained notes across consecutive active bars.
This is instrumental MIDI playback; the files contain no sung vocal recording.

## Live validation — December 6, 2026

- Phone advertised via the vendored Android MdnsService; the desktop discovered
  it via Bonjour and completed a real Zenoh TCP clock exchange.
- Desktop advertised via Bonjour; the phone discovered it via the vendored
  Android MdnsBrowser and connected over Wi-Fi. Neither direction used a manual IP.
- The user confirmed The Entertainer played from both and sounded aligned.
- A roughly 3.5-minute run continued while the phone was on Home with its
  foreground music service active. In the saved final 80-second telemetry window,
  estimated drift was -14.8 to -2.9 ms (median absolute 6.6 ms); minimum RTT was
  10.5 ms. These are software estimates, not acoustic measurements.
- Shared pause reached the phone at its scheduled deadline and the desktop UI
  showed Paused. Local logs remain in ignored inspection/lan-phone-playback.log.
- Trade bars was tested live on The Entertainer. Desktop and phone logs showed
  complementary host/guest turns at each bar, and the user confirmed that the
  devices alternated successfully. The desktop UI displays the current bar/turn.
- The group arrangement was also tested live: phone in A, desktop in B, four
  bars per cue. Both logs showed A-only, B-only and A+B cues, and the user
  confirmed hearing solo groups followed by unison. A three-peer TCP test
  additionally verifies two guests sharing one group; physical testing used
  the desktop and one phone.
- A later three-player run added the WASM viewer through the paired WebSocket
  gateway: desktop in A, phone and browser in B. The host counted two ready
  guests and received a browser start acknowledgement. The browser displayed
  the A+B cue and approximately +1 ms estimated drift in the captured sample.
  This is a software timing estimate, not an acoustic synchronization measurement.
- Live late joining preserved shared sequence 1: WASM received a targeted seek
  to 65.390 seconds, and the phone left/rejoined at 79.020 seconds. The host
  continued without a restart. Captured browser estimated drift was about +0.3 ms;
  subsequent phone samples were about +0.9 to +2.1 ms. These are software clock
  estimates, not microphone measurements.
- The initial live test exposed CPAL 0.16's mixed Android timestamp origins;
  that historical workaround is replaced by released CPAL 0.18.2 with upstream timestamp fixes.

Library tests cover tempo/meter changes, alternating PCM with sustained notes,
scheduled starts/cancellation, actual Zenoh TCP peers and cross-process iceoryx2.
The viewer runs Android clock regression tests on the phone and owns patched discovery/Java bridge CI. e_midi CI checks upstream Android audio and explicit-endpoint networking, desktop discovery/IPC, and browser transport.

The e_midi 0.2.0 source is release preparation. The viewer’s zeroconf/CPAL patches have not been accepted upstream.

## Android dependency patches

CPAL 0.18.2 is used directly from crates.io. It includes the upstream AAudio clock-origin and hardware-frame projection fixes; no CPAL patch is required. Android networking with explicit host addresses uses upstream dependencies.

Automatic Android discovery still requires the viewer's [zeroconf Android NSD patch](https://github.com/davehorner/1-visible-dave/tree/main/vendor/zeroconf). Copy that directory into your application and configure:

```toml
[patch.crates-io]
zeroconf = { path = "vendor/zeroconf" }
```

Follow its VENDOR.md for Java/JNI initialization and R8 requirements. Cargo patches do not propagate from published libraries.

## Relaying a BLE clock to LAN

A native participant can join BLE and then call `start_network(Options::host())`.
It keeps its BLE follower transport and publishes a LAN relay endpoint instead
of becoming a second playback authority. Other native and browser participants
join that endpoint normally. Start, pause, and song requests go to the BLE host;
its accepted commands and clock deadlines flow back to every LAN guest.

`Status.relay` identifies this mode, while `Status.host` remains false. Use
`native_port` and `browser_endpoint` for pairing. The BLE clock must be ready
before guests can synchronize. A random TCP port and random WebSocket port are
used by default. LAN discovery remains optional; QR pairing works without it.
Leaving the session stops the upstream and downstream links. BLE loss stops
relay clock replies, and LAN clients pause after their clock timeout.
