# Windows IPC startup crash investigation

Tested 2026-12-11 on Windows x86_64 with isolated `emidi_stress_*` resource
prefixes and `stress_*` service names. Only spawned test PIDs were killed.
The application's live IPC namespace was not used. Raw JSONL, stdout/stderr,
and surviving service-file copies are preserved under the workspace's
`target/ipc-stress-*` directories. No stale-resource sweep or force-delete was
used during reproduction.

## Results

- Released iceoryx2 0.10.1: first eight-process crash round reproduced persistent
  `HangsInCreation` in both fresh probes (~1050 ms). Four workers were killed;
  survivors also returned `DoesNotExist`, and a separate worker panicked in
  `DeadNodeView::acquire_cleaner_lock` after a dead-to-alive monitor observation.
- Current upstream main `7b5c6061503a8429907e80d93f57cdf395d6dad2`
  (2026-12-10, version 0.10.999): standalone Rust reproducer, no e_midi dependency
  and no fallback logic. The first crash round reproduced the cleanup panic.
- With the cleanup-panic candidate: five rounds / 51 starts / 20 forced kills
  reproduced persistent `HangsInCreation` in both probes of round five. This
  proves the non-panicking cleanup change is not a fix for the service hang.
- No-kill control with the cleanup candidate: 30 rounds / 301 starts, zero
  unexpected failures. Each worker created a publisher/subscriber and received
  IPC messages before normal exit.
- Deterministic fault injection: pause `static_storage::file::Locked::unlock`
  after content write + `sync_all`, before `set_permission(FINAL_PERMISSIONS)`.
  Kill that creator. All three fresh probes return `HangsInCreation` after
  1005, 1005, and 1007 ms. The incomplete `.service` file survives.

- Full crash soak with the panic candidate, no fault hook: 30 rounds / 301
  starts / 120 intentional kills / 66 unexpected failures. Of those failures,
  48 were `DoesNotExist` and 18 were `HangsInCreation`. No watchdog timeouts.
  The 18 hang failures were the two fresh probes in nine separate crash rounds.
- All 11 upstream library unit tests pass with the cleanup-panic candidate.
  The targeted regression was also checked red on the original panic behavior.

## Root cause demonstrated

File-backed static storage becomes visible at its final name while still
initialized with `INIT_PERMISSIONS`. A creator killed before the permission
transition leaves the file permanently unfinished. Service startup waits for
initialization, then times out. `read_static_service_config` treats
`InitializationNotYetFinalized` like `DoesNotExist`, so dead-node cleanup can
remove the corresponding service tag without reclaiming the unfinished file.
The killed creator's serialized service file was preserved in the evidence.

This is a crash window, not a MIDI/Pd or BLE fault. Longer creation timeouts and
additional recovery bus names cannot complete a file whose creator is dead.

## Upstream changes

A small independent candidate is on branch `fix/windows-ipc-crash-recovery`
in the local upstream checkout. It turns `InstanceStillAlive` during cleaner
acquisition into a recoverable cleanup error, without deleting any resource.
A regression test simulates a stale dead-node view of a live node and verifies
that cleanup returns an error and that the live node remains present.
The test fails on original upstream (panic, exit 101) and passes with the patch.

The persistent-hang fix needs crash-safe static-storage publication, or durable
creator ownership plus serialized, identity-checked reclamation. Prefer building
and syncing an unpublished temporary file and atomically publishing the finished
file. The implementation must preserve create-exclusive semantics, handle two
creators, map publication conflicts into retryable create errors, and clean up
unpublished temporary files after death. It must cover node details and service
tags too, since they share this static-storage abstraction. A timeout followed
by unconditional deletion at the final path is unsafe: it can delete a live or
newly recreated service. This architectural fix is not implemented or claimed
validated here.

Related upstream design discussion: https://github.com/eclipse-iceoryx/iceoryx2/issues/1771
The documented stale-resource failure category is also in upstream FAQ.md.

## Reproduce

See [standalone reproducer](ipc-startup-repro/README.md) and
[runner](stress-audio-ipc.py). The runner records exact child PIDs, phase events,
forced kills, exit codes, and service names, and requires fresh output directories.
Use `--kill-count 0` as the no-crash control and `--keep-going` for a full soak.

The deterministic experiment's temporary library fault hook is preserved as
`target/ipc-stress-deterministic/fault-hook.txt`; it was removed from the
upstream working tree after testing. It is not a production change.

## Implemented publication fix and upstream PR

The full change is now submitted as
https://github.com/eclipse-iceoryx/iceoryx2/pull/2339 for issue #2338, branch
`davehorner:iox2-2338-crash-safe-static-publication`, commit
`f7622f7` (full commit is in the upstream checkout).

File-backed `create(contents)` now initializes an unpublished staging file and
atomically publishes the complete configuration without replacing another
creator. Windows uses MoveFileExA without replacement; POSIX uses link/unlink.
Service creation uses this complete-content API. Explicit create_locked name
reservations remain unchanged. The earlier investigation's statement that the
architectural fix was not implemented describes the pre-fix state.

Using the actual PR reproducer: 301 starts / 120 forced exits, all 60 fresh
probes recovered, zero HangsInCreation errors. Eight concurrent openers returned
transient DoesNotExist during forced teardown. Windows and Linux each passed
13 unit tests and 64 static-storage conformance tests. Windows Clippy passed
with warnings denied. The PR includes both fixes, deterministic regressions,
the standalone child, and the Python crash runner.

Unpublished .creation_tmp files can remain after an abrupt exit; they are not
advertised services and cannot reserve a service name. The PR does not add a
global file sweep or automatically repair pre-existing orphaned public files
from older releases. It is not yet merged, released, or installed in e_midi.
