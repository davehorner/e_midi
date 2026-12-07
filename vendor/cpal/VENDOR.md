# CPAL 0.16.0 Android output timing fix

Source: crates.io CPAL 0.16.0, upstream RustAudio/cpal commit
`36b9fed079e3d3066acaa58b1ae935caf5c2bfb1`.
The upstream Apache-2.0 license is preserved in LICENSE.

The upstream AAudio output callback uses elapsed stream age as `callback` and
an absolute CLOCK_MONOTONIC hardware timestamp as `playback`. Subtracting these
gave a roughly 21-hour output latency on the test phone, breaking scheduled music.

Local changes are confined to the Android libc dependency and AAudio output
timing in src/host/aaudio/{mod,convert}.rs. Both callback and playback now use
CLOCK_MONOTONIC. The hardware frame timestamp is projected to the first output
frame of the current buffer using frames_written and the stream sample rate.
When a hardware timestamp is unavailable during startup, queued frames provide
a bounded fallback estimate. Input timing and other backends are unchanged.

Two Android regression tests cover absolute time origins and fallback bounds;
both passed on the connected phone. A live desktop/phone e_midi run confirmed
aligned music after this fix. Software timing does not establish acoustic or
sample-perfect alignment.

Root `[patch.crates-io]` selects this copy. Preserve this patch when refreshing
the vendor directory; do not overwrite it with `cargo vendor` without reviewing
the upstream fix. This patch has not been submitted upstream.
