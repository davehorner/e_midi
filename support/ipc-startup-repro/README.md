# Standalone iceoryx2 startup crash reproducer

This executable has no e_midi, audio, UI or recovery-bus dependency. It uses
iceoryx2's normal `NodeBuilder`, `open_or_create`, publisher and subscriber.
Each run requires an `emidi_stress_` namespace and a `stress_` service name.

From the e_midi repository:

```powershell
cargo build --manifest-path support/ipc-startup-repro/Cargo.toml
python support/stress-audio-ipc.py support/ipc-startup-repro/target/debug/ipc-startup-repro.exe --rounds 30 --output ipc-stress-results
```

Use `--kill-count 0` for a no-crash control, or `--keep-going` to collect all
rounds after a failure. The runner kills only the child PIDs it launched and
leaves isolated IPC resources and diagnostics intact for investigation.
A fresh output directory is required. Do not use live service names.

To test a local upstream checkout, use Cargo's `patch.crates-io.iceoryx2.path`
override when building. The reproducer accepts the extra arguments used by the
e_midi ignored-test runner, but its entry point is a plain Rust `main`.

See [findings](../IPC_STRESS_FINDINGS.md) for measured failures and the separate
cleanup-panic candidate. The latter does not fix the orphaned-service hang.
