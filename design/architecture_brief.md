# osno2 Application Architecture Brief

**Status:** Proposed alpha architecture, based on the product and architecture decisions in the project brief and planning discussion. PlantUML diagrams below are the first architecture model, not implementation contracts for IPC payloads or WezTerm lifecycle hooks.

> **Implementation divergence note:** the shipped alpha differs from this brief in two places, recorded here so the brief stays honest. (1) There is no publish/subscribe: every flow is iceoryx2 request/response, with the status UI polling the Model on a heartbeat interval that doubles as its liveness lease and snapshot fetch. (2) The WezTerm window is created from the Lua `gui-startup` event (launched via `wezterm start`), not `mux-startup`; shell-pane loss is detected by polling `mux.get_pane` from `update-status` in `assets/wezterm.lua`. Sections 4 and 9 below describe the implemented behavior.

## 1. Architectural intent

osno2 is a local-first music system hosted in a dedicated WezTerm window. WezTerm owns the terminal, shell, panes, and terminal rendering. osno2 owns the music view, library model, playback, and music commands. The product must not parse or emulate a shell's terminal stream.

The system is intentionally split into processes:

- A **native shell pane** remains the user's ordinary shell.
- A **status-only UI process** renders the music panel in a dedicated top pane.
- A **Model service process** owns application state and persistent library data.
- A **Playback process** decodes and outputs audio independently of the shell. It is a separate process from the UI, but stops playback if the UI's liveness lease is lost.
- A **session supervisor** coordinates process startup and shutdown for the dedicated WezTerm session.
- A short-lived **CLI controller** is invoked by shell commands such as `osno2 play <query>`.

The desired fault boundaries are explicit: a music or UI failure must not take down the shell; a UI failure must stop playback safely while leaving the shell and CLI usable; closing the osno2 terminal session must stop playback and the other osno2 services.

## 2. Decisions reflected here

| Area | Alpha decision |
| --- | --- |
| Terminal host | WezTerm, launched as a dedicated window/process |
| Layout | Fixed-height music panel at top; native shell below |
| Initial focus | Shell pane |
| Shell implementation | WezTerm starts and owns the shell; osno2 does not parse terminal output or manage shell execution |
| Music interaction | Normal shell commands, with the `osno2` executable acting as the command client |
| UI behavior | Status-only; no app-owned input mode |
| Process boundaries | UI, Model, and Playback are separate processes; CLI commands are transient processes |
| IPC | iceoryx2 between osno2 processes; no Rust objects or database handles cross process boundaries |
| Persistence | Model service is the sole owner of redb and sidecar mutations; no writes to embedded audio-file tags |
| Library | Local files only for alpha; automatic scan and watching; incremental results |
| Platform | Windows-first alpha; keep other platforms practical to support |
| Shutdown | Closing the WezTerm session stops all osno2 services; shell exit stops music and leaves an aborted status visible |

## 3. Component model

The **Model service** is an application service, not a separate redb server. It owns the embedded redb handle, sidecar files, library indexing and mutations, playlist operations, command validation, and the authoritative application state. The **CLI controller** sends intents to it; the UI polls a snapshot (its heartbeat request is also the lease renewal). The **Playback process** owns the decoder and output device, and reports its actual playback state back to the Model service.

```plantuml
@startuml osno2-components
left to right direction
skinparam componentStyle rectangle

actor Developer

component "Session supervisor\nlauncher / lifecycle owner" as Supervisor
component "WezTerm host\nLua startup + native mux" as WezTerm
component "Status panel process\nRatatui, top pane" as UI
component "Native shell process\nbottom pane" as Shell
component "osno2 CLI controller\none process per command" as CLI

package "Model service process" {
  component "Command and state coordinator" as Model
  component "Library service" as Library
  component "Scanner and watcher" as Scanner
}

package "Playback process" {
  component "Playback controller" as Playback
  component "Symphonia decoder" as Decoder
  component "CPAL output" as Output
}

database "redb\nauthoritative library index" as Redb
folder "Metadata sidecars" as Sidecars

Developer --> Shell : ordinary shell input/output
Shell --> CLI : invokes osno2 subcommand
Supervisor --> WezTerm : start dedicated instance / wait for exit
Supervisor --> Model : start / orderly stop
Supervisor --> Playback : start / stop fallback
WezTerm --> UI : launch top pane
WezTerm --> Shell : launch native shell pane\nfocus shell

CLI --> Model : command request / response\niceoryx2
UI --> Model : heartbeat poll (snapshot + lease)\niceoryx2
UI --> Model : periodic liveness lease\niceoryx2
Model --> UI : state and library updates\niceoryx2
Model --> Playback : playback control / stop on UI lease loss\niceoryx2
Playback --> Model : playback status / position\niceoryx2

Model --> Library : validated library operations
Scanner --> Library : discovered files and metadata
Library --> Redb : read/write; single owner
Library --> Sidecars : read/write synchronized records
Playback --> Decoder : decode selected audio
Decoder --> Output : decoded audio frames

note bottom of Model
The Model process is the only redb writer and the only owner
of library mutations. CLI and UI do not open the database.
If UI liveness expires, Model stops Playback but remains
available to the native shell's CLI.
end note

note bottom of Playback
Audio callbacks do not perform IPC, file I/O, decoding,
or UI work. The Playback process coordinates those separately.
end note
@enduml
```

### Process responsibilities

#### Session supervisor

- Acquires the per-user osno2 session lock.
- Starts the Model and Playback processes and the dedicated WezTerm instance.
- Waits for the WezTerm instance to terminate.
- On terminal shutdown, requests graceful service shutdown, waits for a bounded grace period, then reaps remaining osno2 processes using platform-appropriate process containment.
- Handles partial startup: if a required process or WezTerm fails to start, it stops processes already started and reports the error to the launching console.

The supervisor does not implement or render a shell. WezTerm remains responsible for shell startup and pane management.

#### Model service

- Is the single application-model authority for one active osno2 session.
- Exclusively owns the redb database and metadata sidecars.
- Scans configured folders at startup and watches them for changes.
- Publishes incremental scan/library updates.
- Resolves shell command queries and paths, validates requested operations, and manages playlists, ratings, sidecars, and persisted last-played state.
- Routes playback intents to the Playback process and reconciles them with actual Playback status.
- On startup, restores the last-played track as paused; it never automatically resumes playback.

#### Playback process

- Owns Symphonia decoding and CPAL device/output lifecycle.
- Accepts typed playback commands from the Model service.
- Reports actual state and position to the Model service.
- Has a liveness relationship with the Model service. If its controlling Model disappears unexpectedly, playback stops after a bounded timeout.
- Does not open redb or write metadata.

#### Status UI process

- Renders the album art, track information, playback state, and small visualizer in the top pane.
- Polls the Model for a snapshot on a fixed interval (750 ms); each poll response is a self-consistent snapshot and the poll itself renews the UI liveness lease.
- Does not accept normal shell input and does not own playback or library state.
- Can crash or restart without stopping the shell or Model service. If its liveness lease expires, the Model tells Playback to stop audio; the Playback process remains available for shell-issued commands until session shutdown. On reconnect, the UI requests a fresh snapshot before resuming updates.
- Displays a terminal/session-aborted state if the shell exits while the WezTerm window remains open.

#### CLI controller

- Is invoked from the user's native shell, for example `osno2 play <query>`.
- Parses one command, sends a request to the Model service, prints the response or error to that shell's stdout/stderr, and exits.
- Never accesses redb directly and does not run a second app-owned command prompt.
- Provides `stop` as a direct, documented way to stop playback while the status UI is unavailable.

## 4. IPC and data ownership

iceoryx2 is the IPC transport, not the durable data store and not a process supervisor. Use messaging patterns according to the communication:

| Flow | Suggested pattern | Reason |
| --- | --- | --- |
| CLI to Model commands | Request/response | Each shell command needs an explicit result or error |
| UI to Model initial snapshot | Request/response | UI needs a consistent starting state |
| Model to UI ongoing status/library changes | Request/response polling (implemented) | UI is a read-only observer; each heartbeat poll returns the current snapshot and renews the UI lease, so no subscription state can drift |
| Model to Playback controls | Request/response | Playback requests should be ordered and failures observable |
| Playback to Model telemetry | Request/response status replies (implemented) | Actual playback state is reported back on every control/status response; there is no separate telemetry channel yet |
| Session lifecycle | Explicit stop/aborted messages | Shutdown and shell-abort conditions must not depend on UI health |

iceoryx2 services are decentralized; the diagram does not imply a central IPC broker. Keep payloads compact and define them as explicit protocol messages: operation enums, stable track IDs, numeric state, correlation/request IDs, protocol version, and bounded or dynamic byte payloads for user-supplied text and paths. Do not send `String`, `Vec`, `PathBuf`, `LibraryTrack`, or other ordinary Rust heap-owning objects directly as shared-memory payloads.

Because the implemented UI transport is polling rather than subscription, there is no snapshot/subscription race to reconcile: every heartbeat response is a complete snapshot, and a reconnecting UI simply resumes polling. If publish/subscribe is ever introduced, it must subscribe before requesting the snapshot and reconcile by sequence/version. Full track records should remain owned by the Model service and be fetched through its API; IPC should send IDs and only the fields needed for the current view.

### Persistence rules

- redb is the authoritative searchable library index and application persistence store.
- Sidecars are maintained by the Model service as human-readable records/snapshots; they are not independently writable by the UI, CLI, or Playback process.
- Metadata edits update the database and sidecars only. They do not modify embedded audio-file tags.
- Playlist and last-played state are persisted through the Model service.
- The database path is shared configuration, not an IPC payload. The Model service is the only process that opens it for writing.

## 5. Deployment and process ownership

```plantuml
@startuml osno2-deployment
skinparam componentStyle rectangle

node "Windows user session\n(alpha target)" {
  artifact "osno2 launcher\nSession supervisor" as Supervisor

  node "Dedicated WezTerm GUI instance" as WezTerm {
    artifact "osno2-managed Lua startup config" as Lua

    node "Top pane" as TopPane {
      artifact "osno2 status UI process" as UI
    }

    node "Main pane" as ShellPane {
      artifact "User's configured shell" as Shell
      artifact "Transient osno2 CLI process" as CLI
    }
  }

  node "Model service process" as ModelProcess {
    artifact "Command/state coordinator" as Model
    artifact "Library service + scanner/watcher" as Library
    database "redb index" as Redb
    folder "Metadata sidecars" as Sidecars
  }

  node "Playback service process" as PlaybackProcess {
    artifact "Symphonia decoder + CPAL output" as Playback
  }
}

Supervisor --> WezTerm : starts dedicated GUI; monitors lifetime
Supervisor --> ModelProcess : starts / shutdown request
Supervisor --> PlaybackProcess : starts / shutdown fallback
Lua --> UI : launches status pane
Lua --> Shell : launches native shell pane
Shell --> CLI : normal command invocation
CLI --> Model : iceoryx2 request/response
UI --> Model : heartbeat poll (snapshot + lease)
Model --> Playback : playback control
Playback --> Model : playback status
Library --> Redb : sole writer
Library --> Sidecars : reads/writes

note right of Supervisor
If a second no-argument osno2 launch finds a live session,
prefer focusing/reusing it. If that is not reliable on the
installed WezTerm instance, fail with a clear message rather
than start a second independent Model/Playback pair.
end note

note bottom of WezTerm
WezTerm owns the terminal panes and shell. osno2 does not
forward or parse shell terminal bytes.
end note
@enduml
```

### Single-session policy

For the alpha, prefer **one active osno2 session per user**. A second no-argument launch should focus/reuse the existing dedicated window when WezTerm can do so reliably. If it cannot, report that the session is already running and how to reach or close it; do not silently create duplicate playback services or competing Model writers. Shell-invoked CLI commands always target that active Model service.

This policy reduces confusing duplicate playback and avoids unnecessary multi-process database concurrency. redb has explicit cross-process concurrency modes, but osno2 does not need multiple Model writers for its alpha workflow.

## 6. Command and playback flow

```plantuml
@startuml osno2-command-flow
autonumber
actor Developer
participant "WezTerm native shell" as Shell
participant "osno2 CLI controller" as CLI
participant "Model service" as Model
database "redb" as Redb
participant "Playback process" as Playback
participant "Status UI" as UI

Developer -> Shell : osno2 play <query-or-path>
Shell -> CLI : start transient command process
CLI -> Model : PlayRequest(query/path, request_id)
Model -> Redb : resolve track / update last-played state
Redb --> Model : track ID + model-owned metadata
Model -> Playback : LoadTrack(track ID, resolved path)
Playback --> Model : accepted / unavailable
Playback -> Model : playback state and position updates
Model -> Redb : persist state where required
UI -> Model : heartbeat poll for current track/status (Model replies with snapshot)
Model --> CLI : command result or actionable error
CLI --> Shell : stdout/stderr

note over CLI,Model
IPC carries compact protocol messages, not Rust domain objects.
The Model owns validation and database access.
end note
@enduml
```

## 7. Startup, shell exit, and shutdown

The lifecycle has three important transitions:

1. **The UI process exits while the shell remains open.** The Model detects UI liveness loss and stops playback. The shell and Model remain usable, so `osno2 stop` and other CLI commands still work.
2. **The shell pane exits while the WezTerm window remains open.** Stop music and backend work; leave the UI pane visible with a clear “Shell aborted” state.
3. **The WezTerm window/session closes.** Stop and reap all osno2 processes. No playback may survive the terminal session.

```plantuml
@startuml osno2-session-lifecycle
autonumber
actor Developer
participant "Session supervisor" as Supervisor
participant "WezTerm GUI" as WezTerm
participant "Lua startup/lifecycle config" as Lua
participant "Native shell pane" as Shell
participant "Status UI pane" as UI
participant "Model service" as Model
participant "Playback process" as Playback

Developer -> Supervisor : launch osno2
Supervisor -> Model : start Model service
Supervisor -> Playback : start Playback process
Supervisor -> WezTerm : start dedicated GUI instance
WezTerm -> Lua : evaluate app-scoped config / startup event
Lua -> UI : create top status pane
Lua -> Shell : create native shell pane
Lua -> Shell : focus shell
UI -> Model : begin liveness lease

alt UI process exits; shell and WezTerm remain open
  Model -> Playback : StopPlayback (UI lease expired)
  Playback --> Model : stopped
  note over Shell,Model
  Shell remains usable. The Model remains available to CLI
  commands, including an explicit stop request.
  end note
else Shell pane exits; WezTerm remains open
  Lua -> Supervisor : ShellExited(session_id)
  Supervisor -> Model : stop session / shell-aborted reason
  Model -> Playback : StopAndShutdown
  Playback --> Model : stopped
  Model -> UI : final ShellAborted status
  Model --> Supervisor : shutdown complete
  note over UI,WezTerm
  UI remains visible with the aborted status until the
  user closes the dedicated WezTerm window.
  end note
else Dedicated WezTerm window closes
  WezTerm --> Supervisor : GUI process exits
  Supervisor -> Model : graceful shutdown
  Model -> Playback : StopAndShutdown
  Playback --> Model : stopped
  Model --> Supervisor : shutdown complete
  Supervisor -> Playback : force-reap after grace timeout, if needed
  Supervisor -> Model : force-reap after grace timeout, if needed
end
@enduml
```

### Shell-exit detection is a prototype risk

The current documented WezTerm multiplexer events include startup and process-statefulness hooks, but do not document a dedicated `pane-exited` callback. The architecture must not assume that such a callback exists. A candidate is a small WezTerm Lua lifecycle watcher that records the shell pane ID and periodically checks it through the documented mux pane lookup API; if absent, it sends `ShellExited` to the supervisor. This needs a focused prototype against the supported WezTerm version before the process-lifecycle design is considered validated.

Do not solve this by reintroducing an osno2-managed PTY shell wrapper: that would conflict with the decision that WezTerm owns shell startup and shutdown. If the Lua/mux approach proves unreliable, revisit the requirement or explicitly approve a shell-exit integration mechanism before implementation.

## 8. Failure behavior

| Failure | Expected behavior |
| --- | --- |
| Status UI crashes | WezTerm shell and Model remain usable; Model stops Playback when the UI liveness lease expires; `osno2 stop` still works; a restarted UI resynchronizes from Model |
| Playback process crashes | Shell remains usable; Model reports playback unavailable; UI shows the error; CLI receives actionable failures |
| Model process crashes | Shell remains usable; Playback detects loss of its model lease and stops; UI shows service unavailable; CLI reports connection failure |
| Shell pane exits | Playback stops; Model shuts down; UI remains with “Shell aborted” while the WezTerm window is open |
| WezTerm session closes | Supervisor sends graceful shutdown to Model/Playback and force-reaps stragglers after a timeout |
| Startup partially fails | Supervisor stops already-started services and reports the startup error to the launching console |

Errors from shell-invoked commands are returned to that shell's stderr. Background failures are represented in Model/UI state and logged by their owning process; the architecture must not print asynchronous output into the user's shell and corrupt its prompt.

## 9. WezTerm integration and user configuration

WezTerm is implemented in Rust, but the documented integration surface for pane layout is its Lua configuration/mux API and command-line interface—not an external, stable Rust API for manipulating WezTerm internals. The implemented integration launches `wezterm start --config-file <osno2-owned config> -- <exe> --alpha-ui`; the Lua `gui-startup` handler creates the window, splits the status pane above the native shell pane, and focuses the shell. Shell-pane loss is detected by the `update-status` handler polling `mux.get_pane` for the recorded shell pane ID and notifying the Model when it disappears. Keep the generated osno2 config in osno2's own configuration directory and never overwrite the user's existing WezTerm configuration.

Configuration should apply only the osno2 layout and required window behavior. Preserve the user's settings where this can be done through a supported, understandable mechanism; do not attempt fragile arbitrary Lua config merging. If preservation cannot be achieved cleanly, document that the dedicated osno2 window uses an app-scoped configuration and leave the user's normal WezTerm configuration untouched.

## 10. Open implementation risks and validation gates

1. **WezTerm lifecycle integration:** prove shell-pane exit detection and full-window shutdown with the Lua/mux API. No undocumented pane-exit callback is assumed. (Implemented as `gui-startup` pane creation plus `update-status` `mux.get_pane` polling in `assets/wezterm.lua`; validated live on Windows 2026-12-21 — window/panes, shell CLI playback, teardown — with the shell-exit path still to be exercised by a human at the keyboard.)
2. **Process containment:** verify on Windows that the supervisor can stop Model/Playback after WezTerm closes, including forced termination. Add an equivalent process-group strategy before claiming Unix support.
3. **iceoryx2 payloads:** define and test bounded/dynamic payload handling for queries and paths. Ordinary `String`, `Vec`, `PathBuf`, and serde domain structs cannot be sent as zero-copy payloads directly.
4. **Service readiness and restart:** specify how CLI commands behave during startup, shutdown, and Model/Playback failure; define request timeouts and idempotency for stop/shutdown.
5. **UI liveness and resynchronization:** verify that a crashed UI causes Playback to stop within the lease timeout, that the shell CLI remains usable, and that a restarted UI gets a consistent snapshot without missing updates.
6. **Singleton behavior:** test a second launcher invocation and a CLI command from the active shell. Reuse/focus if reliable; otherwise fail safely rather than create a second independent session. (Implemented as fail-safely: the launcher takes a per-config-tree session lock — named mutex on Windows, `flock` on Unix — before clearing the IPC runtime or spawning anything; a second launch exits with a clear error and leaves the live session untouched. Validated live 2026-12-21. Focusing the existing window instead is a possible refinement.)
7. **Sidecar consistency:** define recovery when a sidecar and database entry disagree, with redb remaining the authoritative index and the Model service owning reconciliation.
8. **WezTerm configuration layering:** verify the least invasive supported way to retain user preferences while providing the osno2 pane layout.
9. **Windows-first media pipeline:** validate Symphonia, CPAL device selection, iceoryx2 IPC, WezTerm process lifetime, and shutdown together on Windows before broadening platform claims.

## 11. Reference documentation

- [WezTerm mux Lua API](https://wezterm.org/config/lua/wezterm.mux/index.html)
- [WezTerm pane split API](https://wezterm.org/config/lua/pane/split.html)
- [WezTerm gui-startup event](https://wezterm.org/config/lua/gui-events/gui-startup.html)
- [WezTerm exit behavior](https://wezterm.org/config/lua/config/exit_behavior.html)
- [iceoryx2 Rust API](https://docs.rs/iceoryx2/latest/iceoryx2/)
- [iceoryx2 dynamic request/response example](https://github.com/eclipse-iceoryx/iceoryx2/tree/main/examples/rust/request_response_dynamic_data)
- [iceoryx2 platform abstraction and supported platforms](https://ekxide.github.io/iceoryx2-book/main/how-to/customize-the-platform-abstraction.html)
- [redb multi-process concurrency modes](https://docs.rs/redb/latest/redb/enum.ConcurrencyMode.html)
