# zeroconf 0.18.0 Android patch

Source: the crates.io `zeroconf` 0.18.0 release, upstream
<https://github.com/windy1/zeroconf-rs>, commit
`d3a46eb6a8f92d0b62292a1aeb1a86848642d2b5`, `zeroconf/` subdirectory.
The upstream MIT license is preserved in LICENSE.

This repository's root `[patch.crates-io]` selects this directory for all
consumers of zeroconf 0.18.0, including future e_midi network features.
Cargo patches apply at the final application's workspace root; a published
e_midi dependency cannot force this patch on its consumers.

Local changes:

- Android aliases for MdnsService, MdnsBrowser, EventLoop and TxtRecord.
- Android NsdManager registration, discovery, serialized resolution, removal,
  TXT records, errors and drop cleanup behind the existing Rust traits.
- Bounded Java event queue; callbacks run on the Rust thread calling poll.
- JNI stores application context and the bridge class, preserving the app class
  loader on attached worker threads without retaining an Activity.
- Avahi dependency restricted to Linux, avoiding an Android Avahi build.
- Existing Bonjour/Avahi implementations remain in place.

Android integration: package `android/src` as Java sources, declare INTERNET,
load the Rust shared library, then call `NsdBridge.initialize(applicationContext)`.
The host library must export `Java_org_zeroconf_android_NsdBridge_initialize`
and delegate it to `zeroconf::android::initialize_from_java` using the re-exported
`zeroconf::android::jni` types. Visible Dave's music.rs contains that small shim.
Consumer R8 configurations must keep `org.zeroconf.android.NsdBridge` and its
JNI-called start/poll/close methods (see android/consumer-rules.pro).

Use the standard prelude and API on Android, just as on desktop:

```rust,ignore
use zeroconf::{prelude::*, MdnsBrowser, ServiceType};
let mut browser = MdnsBrowser::new(ServiceType::new("e-midi", "tcp")?);
browser.set_service_callback(Box::new(|event, _| println!("{event:?}")));
let events = browser.browse_services()?;
events.poll(std::time::Duration::from_millis(100))?;
// Dropping events stops discovery. Keep polling on a worker thread.
```

API 21+ is required. Android currently supports automatic host/default network
and the local domain. Explicit interfaces, custom hosts/domains and subtypes
return errors instead of silently ignoring the request. Legacy NSD resolution
is serialized; an in-flight resolution cannot be cancelled, but results after
drop are suppressed. Discovered TXT values follow the crate's string API.

Validation commands:

```text
cargo check --manifest-path vendor/zeroconf/Cargo.toml
cargo check --manifest-path vendor/zeroconf/Cargo.toml --target aarch64-linux-android
cargo clippy --manifest-path vendor/zeroconf/Cargo.toml --target aarch64-linux-android -- -D warnings
```

This is a local upstream-oriented patch; it has not been submitted or accepted
upstream. Cross-compilation does not verify real LAN discovery or sound timing.
Local checks passed on Windows and Android, as did the app's Java compilation
and desktop/WASM/Android Rust checks. On the connected Android phone, 3 backend
validation tests and 15 shared TXT-record tests passed. Live desktop/phone
discovery subsequently passed in both directions through this vendored crate,
and the user confirmed both synchronized and alternating-bar music playback.
See ../../docs/network-music.md for the live-test details.
When updating: compare the named upstream files (Cargo.toml, src/lib.rs,
src/macros.rs, src/error.rs), retain src/android.rs and android/, and rerun checks on Android
and desktop before updating the pinned version. Cargo.toml.orig records the
unmodified release source manifest; Cargo.toml is the active patched manifest.
