# Alpha Milestones and Test Plan

## Intent

Build the smallest useful vertical slice that proves osno2's architecture without reviving the old embedded-shell design. The alpha spine is:

- A dedicated WezTerm window with a status-only top pane and a native shell below.
- Shell-native commands (`osno2 play <path>`, `pause`, `resume`, `stop`, `status`).
- Separate Model and Playback processes communicating through iceoryx2.
- Model-owned persistence and state; Playback reports actual state.
- Playback stops when the UI liveness lease expires, the shell exits, or the WezTerm session closes.

The first slice will use a directly supplied local file path. Configured-directory scanning, metadata editing, playlists, album art, and visualizers remain product goals, but are later milestones. This keeps the first alpha small enough to validate before expanding the model and IPC protocol.

## Baseline

- At kickoff, `cargo test --all-targets` succeeded but ran **zero tests**. The alpha now has protocol, state, decoder, output-conversion, fake-sink, Model, UI-parser, and process-boundary coverage.
- The project still contains a legacy PTY/VT100 terminal worker. It is not the alpha shell architecture and should not be extended for this work.

## Current implementation status

- **M1 — implemented:** bounded, versioned byte frames, command correlation, playback/session states, and fail-closed decoding. Includes paused restoration, UI lease, shell-abort, and status parsing tests.
- **M2 — partial:** the Model-owned redb store persists and restores the selected path. Startup asks Playback to load it paused; a missing/unloadable saved file degrades to stopped. Preferences, sidecars, and corruption recovery remain open.
- **M3 — prototype:** long-lived Model and Playback services communicate over iceoryx2 0.10.1 byte-slice request/response IPC. Process tests cover status, UI heartbeat, shell-abort, shutdown, and unavailable Model behavior. Duplicate-session policy is now enforced by the launcher session lock (see M5); reconnect/failure stress coverage remains open.
- **M4 — implemented (Windows):** Symphonia decoding, bounded CPAL output, and paused output preparation are implemented and smoke-tested on a physical output device (play/pause/resume/stop driven through the real session). Hardware-independent generated-audio and fake-sink tests remain the CI-facing coverage.
- **M5 — validated on Windows (2026-12-21):** the launcher supervises Model, Playback, WezTerm, and descendants in a Windows kill-on-job-close Job Object. Live smoke test confirmed: dedicated window with status pane over a native shell (`ui=connected`), shell-CLI playback commands against the real audio device, last-track restore paused on relaunch, second-launch rejection via the session lock without disturbing the live session, and complete process teardown on launcher exit. Still open: shell-exit ("Shell aborted") path under a human at the keyboard, and any non-Windows validation.
- The alpha uses no PTY/VT100 path. WezTerm owns terminal behavior and shell input.
- Latest code validation: `cargo fmt --all -- --check` and `cargo test --all-targets` pass (39 library tests, 13 binary tests, 3 IPC integration tests).
- Earlier restricted Windows AppContainer runs denied iceoryx2 runtime-directory creation. The current process tests passed in the available environment; continue to run them where the runtime directory is permitted.

## Milestones

### M1 — Pure protocol and state contract

Add deterministic unit tests before wiring processes together.

Assertions:

- A shell command's path/query survives protocol conversion exactly, including spaces and non-ASCII characters.
- Oversized payloads return an explicit error; they are never silently truncated.
- Unknown protocol versions and command tags fail closed with a useful error.
- A new Model restores the last-selected track as `Paused`, never `Playing`.
- UI lease loss changes playback intent to stopped; shell-exit changes the session to aborted/stopped.
- A failed play request never reports `Playing` optimistically.

### M2 — Model persistence

Use a temporary database path and sidecar directory; tests must not touch `dev_env` or a user's music/config folders.

Assertions:

- Last-track and user playback preferences survive Model recreation.
- Reopening restores the track paused.
- Sidecar/database writes are owned by the Model API.
- Playing a direct file never modifies the source audio file.
- Invalid/corrupt persisted data yields an actionable error or recoverable fallback, not a process panic.

### M3 — Real iceoryx2 process boundary

Exercise the actual binary roles, not only an in-memory mock. Give each test a unique service/session name and a bounded startup timeout.

Assertions:

- A Model process becomes discoverable and serves a request/response `status` request.
- A CLI request receives a correlated success or error response and exits within a timeout.
- Missing Model produces a clear CLI error instead of hanging.
- UI polling heartbeats can reconnect and receive a current Model snapshot without resuming playback.
- A second Model cannot silently become a competing database writer/session.

### M4 — Playback pipeline without hardware, then with hardware

Separate deterministic decode/state tests from the physical output device check.

Assertions:

- A checked-in or generated small audio fixture decodes through Symphonia to PCM without CPAL/device access.
- Playback commands drive a fake/test sink through load, play, pause, resume, and stop transitions.
- Decode failure or unsupported audio returns an error and leaves the reported state non-playing.
- Windows manual smoke test: a real file plays through the selected CPAL device; pause and stop take effect; closing the Model/lease stops output.

### M5 — WezTerm host and lifecycle smoke test

Keep terminal-host validation separate from ordinary `cargo test`, and run it on the supported Windows alpha environment.

Assertions:

- The dedicated window creates the status pane above a native PowerShell pane and focuses the shell.
- Normal shell echo, command execution, Ctrl+C, resize, and Unicode input work without duplicate or intercepted input.
- The app uses an osno2-owned config and does not overwrite the user's WezTerm config.
- UI process exit stops audio while the shell and CLI remain usable.
- Shell exit stops audio and leaves “Shell aborted” visible while the WezTerm window remains open.
- Closing the dedicated WezTerm session leaves no Model or Playback process after the shutdown grace period.
- A second launcher reuses/focuses the active session if reliable; otherwise it reports the existing session without starting duplicates.

Shell-pane exit detection is a known risk: WezTerm's documented mux event list does not expose a dedicated pane-exited callback. Validate the proposed Lua pane-liveness watcher before making this gate pass.

### M6 — Library features after the vertical slice

Add these once M1–M5 are passing:

- Startup scan of configured local folders with incremental result delivery.
- Watcher updates and stable track IDs across rescans.
- Invalid, corrupt, non-audio, and video inputs are skipped/reported without aborting a scan.
- Database/sidecar reconciliation, playlists, and metadata/rating edits.
- Artwork extraction/cache and a modest visualizer.

## Test harness rules

- Keep pure tests fast and hardware-independent.
- Use temporary paths and unique IPC service names; always clean up child processes and temporary files.
- Put timeouts on process startup, IPC requests, and shutdown waits so a regression cannot hang the suite.
- Make process tests assert externally observable behavior (response, state, process exit), not private implementation details.
- Gate WezTerm and physical audio checks behind explicit Windows integration instructions/environment, and report when they were not run.
- Run the narrow tests for each change first, then `cargo fmt --all -- --check`, `cargo test --all-targets`, and `cargo check --all-targets` before considering the alpha milestone complete.
