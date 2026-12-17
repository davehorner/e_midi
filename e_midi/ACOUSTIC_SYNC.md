# Acoustic synchronization (experimental)

The native `network` feature exposes `e_midi::acoustic_sync`. Nothing records
or emits sound automatically. No audio is stored or transmitted. Existing
network clock estimation, scheduled transport and DriftSlew remain authoritative.

## Android capture

The application must declare and request Android RECORD_AUDIO permission at
runtime, in the foreground before using the microphone. On 64-bit Android API
28+, call `acoustic_sync::android::RawMicrophone::open()` on a dedicated
worker and repeatedly call `read_block()`. This requests AAudio UNPROCESSED,
mono float PCM at 48 kHz; the negotiated sample rate and hardware frame
timestamps determine the analysis timebase. Missing timestamps are dropped.
An OEM can still process the signal; check Android's
PROPERTY_SUPPORT_AUDIO_SOURCE_UNPROCESSED when integrating an Activity.
API 26/27, unsupported devices, and other platforms can use
`Microphone::open_default()`, whose processing depends on the platform and
whose CPAL timestamps are mapped approximately to Instant at callback arrival.
No claim is made that the default route has noise suppression enabled, or
that opening two microphone streams provides simultaneous raw/processed audio.

An Android host with an existing AudioRecord capture path can instead feed
CaptureBlock values using the capture frame's monotonic timestamp. A/B test
capture presets sequentially under the same acoustic conditions.

## Measurement procedure

1. Warm up the speaker and microphone; keep devices and microphone stationary,
   choose a quiet room, keep levels low, and avoid Bluetooth audio routes.
2. On the emitting Player, call `acoustic_host_now_ms()` and select a host
   timestamp 500–1000 ms ahead. Share that number using the existing transport
   or your test harness (there is no new probe-control packet).
3. Convert that timestamp into each device's Instant:
   `let at = player.acoustic_deadline(host_ms)?;`
   On the emitting player only, call `player.schedule_acoustic_probe(at)?;`
   A standalone device can schedule directly with Instant::now() plus lead time.
4. Begin recording before the deadline; keep a contiguous window of up to 600 ms
   spanning expected arrival. Append timestamped blocks with `append_block`
   (discard the window on false); run `detect(&window, at)` off the audio
   callback. Reject None and repeat. The chirp is 12 ms long.
5. Feed accepted observations into `DelayTracker::observe`. The diagnostics
   report median signed delay, correlation confidence, sample count and drift
   in ppm (at least three detections spanning five seconds). Reset if the
   audio route changes. Delay includes acoustic travel, output/input latency
   and imperfect clock mapping; drift also includes changes in those factors.
6. For a usable output calibration, measure host and follower **separately**
   with the same stationary microphone and equivalent path distances; account
   for any distance difference (~2.9 ms/m). Compare median arrival errors.
   Positive follower-minus-host delay means the follower is acoustically late.
   Explicitly apply only a reliable differential result to the synchronized
   follower via `player.set_acoustic_output_delay_ms(delta_ms)?`.
   The existing DriftSlew then converges toward the corresponding transport
   lead, within its existing ±0.2% rate bound and 2 ms deadband. Calibration
   is bounded to ±50 ms. Set zero to clear; leaving the session clears it too.
   Do not apply the raw one-way measurement or measured ppm directly.

This is a measurement/calibration API, not an automatic acoustic clock
replacement. No Android UI/permission changes, network protocol changes,
adaptive noise cancellation, device-route tracking or automatic calibration
are included. A route change or device movement invalidates the calibration;
the caller must clear it. Equal delay errors from two independent microphone
clocks cannot reliably isolate network clock error.

## Verification

From the repository workspace:

    cargo test -p e_midi --lib --no-default-features --features network acoustic_sync
    cargo check -p e_midi --lib --no-default-features --features network --target aarch64-linux-android

The first command exercises synthetic noisy/inverted clicks, ambiguous echoes,
silence, capture gaps and known drift. Hardware verification: repeat across
raw and default inputs on the same Android device; compare confidence, delay
jitter and drift with a wired reference. Record route, Android API level,
distance and timestamp availability; do not infer absolute clock accuracy
from an uncalibrated acoustic path.
