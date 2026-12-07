# Crate releases through GitHub Actions

The release branch is `master`; day-to-day development uses `develop`.
The `Release-plz` workflow runs after a push to `master`. CI runs on both branches.

1. Prepare the package version, its `CHANGELOG.md`, `LAST_RELEASE`, and the workspace lockfile on `develop`.
2. Validate formatting, Clippy, the native library/CLI, portable catalog, browser transport, and packaged WASM library.
3. Commit only the intended tracked release files. Do not add local media, experiments, or credentials.
4. Fast-forward `master` to the tested commit and push it. The workflow validates the library before publishing.
5. Watch the release job, verify the version on crates.io, and check the generated tag/GitHub release.

The workflow uses the existing `RELEASE_PLZ_TOKEN` and `CARGO_REGISTRY_TOKEN` secrets.
Publication happens in Actions with `release-plz release`, not via a local `cargo publish`.
The following release-PR job runs after publication so it observes the new registry version.

The legacy `release.ps1`/`release.cmd` helper invokes `release-plz update` locally and amends commits.
It assumes the current directory contains a package manifest and changelog; the workspace root
has no package version. It is not required for the Actions flow above.

Browser dependency after the 0.1.14 release:

```toml
e_midi = { version = "0.1.14", default-features = false, features = ["web"] }
```

`release-plz.toml` compares native, portable, and Web feature sets separately.
The shared crate is compared with its default features. Optional media backends
are not enabled by the crate publication or these API comparisons.

## 0.2.0 network release

Both e_midi and e_midi_shared migrate to 0.2.0 because the iceoryx2 0.10.1 event bus is incompatible with 0.7. Upgrade both IPC peers. Network playback is opt-in through `network`, `zeroconf-discovery`, or `web-network`; see [NETWORK_PLAYBACK.md](NETWORK_PLAYBACK.md).

The workspace vendors zeroconf 0.18.0 (Android NSD) and CPAL 0.16.0 (Android output clock fix). Cargo does not propagate dependency patches from a published library: Android applications must copy these vendor directories and apply the root `[patch.crates-io]` entries. Package the zeroconf Java bridge and initialize it as documented in `vendor/zeroconf/VENDOR.md`. Desktop/browser consumers can use the published crate without these Android patches.
