# osno2 — architecture & build review, and the road to 1.0.0

**Status:** living document. Written against the tree at commit
`0c02472` ("Enforce single-session launcher locking"), after the
legacy-quarantine, dependency trim, CLI rework, platform extraction,
`AppPaths` fix, single-session lock, and the first live WezTerm/audio
smoke validation. Companion files: `topology.jsonc` (machine-readable
component manifest) and `architecture.d2` (diagram).

Decisions locked into this roadmap:

- **Network audio for 1.0.0 = remote sources played locally.** osno2
  streams from network servers/URLs and plays on this machine. Casting
  *to* other devices is explicitly out of scope for 1.0.
- **WezTerm integration = dedicated window, polished.** osno2 keeps its
  own app-scoped config and window; embedding into a user's existing
  WezTerm session is not a 1.0 goal.
- **Docs layout = this file + `topology.jsonc` + `architecture.d2`.**

Code standards referenced throughout are `agents.md`: YAGNI, DRY after
the second duplication, fail fast, simple first, delete aggressively,
semantic (verbose) naming, `//!` module docs, `docs/` topology manifest
+ D2 diagram.

---

## 1. Architecture review (current, verified)

osno2 is a Windows-first terminal music player hosted in a dedicated
WezTerm window: a passive status pane (top, fixed height) above the
user's **native shell** (bottom). osno2 never parses or emulates shell
output; WezTerm owns the terminal. Music is controlled by running
`osno2 play|pause|resume|stop|status` in that shell.

One binary (`src/main.rs`) plays every process role; hidden `--alpha-*`
flags select internal roles, visible clap subcommands select music
commands. Processes:

| Process | Role | Owns |
|---|---|---|
| Launcher ("session supervisor") | `src/launcher.rs` | session lock, directory creation, WezTerm config seeding, spawning/supervising everything, IPC-dir hygiene |
| Model service | `src/alpha/model.rs` | authoritative session state (`state.rs`), redb persistence (`store.rs`: last track), command validation, UI lease + shell-abort policy, routing intents to Playback and reconciling *reported* status |
| Playback service | `src/alpha/playback.rs` | decoder + audio device lifecycle; reports actual state only |
| Status UI | `src/alpha/ui.rs` | passive ratatui pane; polls Model every 750 ms (heartbeat = snapshot + lease renewal); takes no input |
| CLI controller | `src/alpha/cli.rs` | one process per shell command; sends one correlated request, prints result, exits |

Transport is iceoryx2 0.10.1 request/response carrying the bounded,
versioned byte frames of `src/alpha/protocol.rs` (32 KiB max payload,
fail-closed decode). Playback pipeline: Symphonia decode thread
(`decoder.rs`) → channel map + linear resample → bounded SPSC ring
(65,536 samples) → CPAL callback that only pops samples or emits
silence (`output.rs`). Platform-specific code (Job Object supervision,
suspended `CreateProcessW`, session mutex) is confined to
`src/platform/` behind a small API; `src/config/paths.rs` resolves
platform directories purely (no side effects) with explicit
`OSNO2_CONFIG_DIR` / `OSNO2_IPC_RUNTIME_DIR` overrides.

Already implemented and validated live on Windows (2026-12-21):
dedicated window with live status pane, shell-CLI playback against a
physical audio device, last-track paused restore, single-session lock
(second launch rejected without disturbing the live session), complete
process teardown on launcher exit.

### What changed since the first review of this document's questions

Done, checked here so the roadmap doesn't re-plan finished work:

- [x] Legacy PTY/VT100 worker quarantined out of the build to
  `deprecated/legacy-worker/` (32 files / 2,644 lines), archived under
  git tag `archive/legacy-worker`
- [x] Direct dependencies trimmed 33 → 18; reserved-for-future deps
  (`opaline`, `rustfft`, `notify`) kept with explanatory comments
- [x] Real clap subcommands + `--version`; hidden internal flags kept
- [x] One `next_request_id()` (seeded atomic counter), one shared
  `TempDirectory`, underscore-hiding names removed
- [x] `AppPaths::resolve()` pure (no creation, no `expect` panics);
  `cfg!(debug_assertions)` dev_env switching replaced by env overrides
- [x] `//!` module docs on all live modules; `.gitignore` rewritten
  (`dev_env/` runtime untracked); unread `assets/default_config.toml`
  deleted; `setup.sh` filename drift fixed
- [x] Platform code isolated in `src/platform/`; `windows` crate is
  target-gated; iceoryx2 console-logger spam silenced via `log` feature
- [x] Single-session lock (named mutex / `flock`), acquired before the
  IPC-dir clear; second launch fails fast with a clear message
- [x] iceoryx2 dead-node cleanup race mitigated (cleanup on
  creation/destruction disabled; launcher clears stale IPC dir at
  session start)

---

## 2. Build & documentation review

**Build:** single-crate Cargo project, edition 2024, `Cargo.lock`
tracked (correct for a binary). `cargo test --all-targets` = 55 tests
(39 lib + 13 bin + 3 IPC process tests), generated-WAV fixtures (no
binary test media), fake-sink/fake-playback seams for hardware-free
tests. Release profile: LTO + `panic = "abort"`.

**Still missing / debt:**

- [ ] No CI. fmt + clippy + test + audit run only by hand. Unix code
  (`platform/unix.rs`, `flock` lock) has never been type-checked —
  cross-check locally is blocked by alsa-sys needing a Linux sysroot.
  *Acceptance:* GitHub Actions job on Windows + Linux running
  `fmt --check`, `clippy --all-targets`, `test --all-targets`.
- [ ] 4 pre-existing clippy warnings remain (2× `is_multiple_of` in
  `output.rs`, 1× `map_or` in `model.rs`, 1× collapsible `if` in
  `tests/alpha_ipc.rs`). *Acceptance:* clippy clean, then `-D warnings`
  in CI.
- [ ] No `rust-version` declared despite edition 2024. *Acceptance:*
  set `rust-version` to the oldest toolchain CI actually tests.
- [ ] No `cargo audit` / `cargo deny` in the workflow (supply chain).
- [ ] `design/*.puml` diagrams and older briefs partially duplicate
  this file; `design/architecture_brief.md` has been corrected where
  it diverged (polling vs pub/sub, `gui-startup` vs `mux-startup`) but
  remains a historical proposal, not the contract. This roadmap +
  `architecture.d2` are the contract; briefs are background.
- [ ] No `SECURITY.md` yet (see §5), no CHANGELOG discipline decided.

**Documentation standard (agents.md) compliance after this change:**
`docs/` exists with `.jsonc` topology + `.d2` diagram ✔, `//!` module
docs on all live modules ✔, this roadmap precise and current ✔.

---

## 3. Road to 1.0.0 — phase overview

| Phase | Theme | Exit gate |
|---|---|---|
| 0 | Foundations leftovers | CI green on Windows+Linux; clippy/audit clean |
| 1 | First-class WezTerm citizen (dedicated window) | M5 human-validated incl. shell-exit path; user-config expectations documented in README |
| 2 | Security hardening | IPC auth enforced in process tests; decoder fuzz smoke; `SECURITY.md` published |
| 3 | Network sources played locally (the 1.0 feature) | Play a Navidrome track + an Icecast stream + a direct HTTPS file end-to-end; no credentials in any persisted file |

Phases 1 and 2 are hardening of what exists; Phase 3 is the only
feature phase. Order matters: Phase 3's protocol v2 should land
*together with* Phase 2's IPC authentication and structured status,
not before them.

---

## 4. Phase 1 — first-class, idiomatic WezTerm citizen

### What WezTerm users expect (and where osno2 stands)

- [ ] **My config is mine.** osno2 must never touch the user's own
  `wezterm.lua`. ✔ Already true: osno2 writes only its managed
  `wezterm-osno2.lua` (marker-checked, refuses unmanaged files) in its
  own config dir, launched via `--config-file`.
- [ ] **My shell is my shell.** Default shell/program, prompt, key
  bindings, copy mode, IME, hyperlinks all behave as in a normal
  WezTerm window. Mostly ✔ (native shell pane, status pane passive),
  but the app-scoped config currently means the user's `default_prog`,
  font, and color scheme do **not** carry into the osno2 window.
  - [ ] Decide and document: inherit what is cleanly inheritable
    (e.g. generate the managed config to `dofile` the user's config
    first, then apply only pane/layout overrides) or explicitly
    document "the osno2 window intentionally uses its own look" in the
    README. Do not attempt fragile arbitrary Lua table merging.
  - [ ] Remove hardcoded `Consolas` / 120×32 / `scrollback_lines=5000`
    assumptions (`assets/wezterm.lua`) in favor of inherited-or-
    documented defaults, overridable from osno2's own config.
- [ ] **No surprises to my other windows.** `--no-auto-connect` ✔;
    osno2 must never grab/close/rearrange pre-existing WezTerm
    windows. Verify and keep.
- [ ] **One session, predictably.** Second `osno2` launch currently
  fails with a clear message ✔. Refinement (optional, after 1.0
  candidate): focus the existing window instead of erroring, if a
  reliable documented mux/CLI route exists on supported versions.
- [ ] **Resize and DPI behave.** Status pane height is currently
  `size = 8` rows at startup; verify behavior on tiny/huge terminals
  and mixed-DPI moves; pane must survive resizes without the shell
  pane collapsing. (Status-pane layout tests exist; GUI check owed.)
- [ ] **Exit means exit.** Closing the osno2 window leaves no orphan
  osno2 processes ✔ (Job Object, validated). Shell pane exiting while
  the window stays open stops playback and shows "Shell aborted" —
  implemented via `update-status` + `mux.get_pane` polling, but the
  human-at-the-keyboard validation is still owed.
  - [ ] Human-validate: type `exit` in the shell pane; confirm audio
    stops, status pane persists with the aborted message, window
    close afterwards reaps everything.
  - [ ] Validate Ctrl+C / Ctrl+Z / Ctrl+D behavior in the shell pane
    is indistinguishable from a plain WezTerm window (the status pane
    must not capture input; initial focus is the shell ✔).
- [ ] **Only documented APIs, pinned expectations.** Stay on
  documented surface: `--config-file`, `wezterm start`, Lua
  `gui-startup`, `mux.spawn_window`, `pane:split`, `update-status`,
  `run_child_process`. ✔ today.
  - [ ] Record the tested WezTerm version range in the README;
    degrade with a clear error (not a hang or half-window) when the
    installed WezTerm lacks a needed API.
- [ ] **Discoverability.** Window title/icon should say osno2; running
  `osno2 --help` explains the two-pane model in one paragraph.
  - [ ] Set window title in the managed Lua config.
- [ ] **Config errors are readable.** A broken managed config should
  surface WezTerm's Lua error, not a blank window. Verify once by
  hand; document the recovery path (delete/regenerate the managed
  file).

### Phase 1 exit gate

Human M5 checklist fully executed and recorded in
`design/alpha_milestones.md`: launch, shell echo/execution/Ctrl+C,
resize, Unicode input, UI-process death (audio stops, shell usable),
shell exit (audio stops, aborted state visible), window close (no
orphans), second launch (clear rejection, session undisturbed).

---

## 5. Phase 2 — security hardening

Threat model in one paragraph: same-user processes are *semi*-trusted
(they can already read the user's files, but osno2 should not hand
them a free "play any file / shut down the session" API unauthenticated);
media files and network streams are *untrusted input* to a native
decoder; credentials for network servers are *secrets* that must never
land in logs, IPC frames, redb, or TOML.

### IPC authentication (highest priority)

- [ ] Per-session capability: the launcher generates a random session
  token, stores it in a user-only file beside the session lock
  (`config_dir/session.token`, `0600` / DPAPI-scoped), passes it to
  Model/Playback via their spawn environment (not argv), and every
  IPC client (CLI, UI) must present it inside the protocol frame.
  Model/Playback reject frames without it.
- [ ] Scope service names per session using the token-derived suffix
  (and/or discover the session via `WEZTERM_PANE`), replacing the
  fixed global names `osno2/model` / `osno2/playback`, so a foreign
  shell/process cannot target the session by guessing names.
- [ ] Process tests: wrong-token request rejected; no-token CLI gets
  a clear error; token file permissions asserted on Windows ACLs.

### Decoder / parser hardening

- [ ] Hard caps in the decode→ring path: max channels (≤ 8), sane
  sample-rate bounds, max buffered resampler frames, max packet size.
  Today a crafted file can force unbounded `Vec` growth in
  `next_chunk`/`StreamingResampler` — with `panic = "abort"` that is a
  hard DoS of the Playback process.
- [ ] Fuzz target for `AudioDecoder::open`/`next_chunk` and
  `protocol::Request::decode` (`cargo fuzz`, run in CI on a schedule).
- [ ] Keep the isolation property: decoding stays in the Playback
  process; nothing untrusted is ever parsed in Model/UI/CLI.

### Local attack surface

- [ ] `which("wezterm")` PATH hijack (`launcher.rs`): a writable dir
  early on PATH plants a fake `wezterm.exe`. Prefer known install
  locations, reject cwd-relative resolutions, document the trust
  assumption in `SECURITY.md`.
- [ ] Managed-config seeding: atomic write (temp file + rename in the
  same directory) instead of check-then-write; treat the marker as
  advisory. (TOCTOU window is small but the fix is cheap.)
- [ ] Windows command-line construction (`platform::windows`
  `build_command_line`): current quoting handles spaces/quotes but not
  trailing backslashes before a quote. Fix to full
  `CommandLineToArgvW`-compatible quoting + tests.
- [ ] Structured protocol v2 (with Phase 3): replace the semicolon
  string status (`state=…;track=<path with ; and =>`) with typed
  fields — fixes both injection-fragility and full-path leakage to
  any IPC client.

### Supply chain & distribution

- [ ] `cargo audit` (and optionally `cargo deny` for licenses/bans) in CI.
- [ ] Release artifacts: checksum file at minimum; code-signing when
  distribution widens. README already documents the unsigned,
  build-from-source installer honestly — keep that posture explicit.
- [ ] Publish `SECURITY.md`: reporting channel, supported versions,
  threat model summary, and the explicit non-goals (same-user malware
  is out of scope; the session token raises the bar, it is not a
  sandbox).

### Phase 2 exit gate

Wrong-token IPC rejected in tests; decoder caps + fuzz smoke recorded;
no remaining `expect()`/`panic` paths reachable from untrusted input
(Play­back worker errors already record-and-report — audit the rest);
`SECURITY.md` live.

---

## 6. Phase 3 — 1.0.0 network playback (remote sources, played locally)

**Scope guard (YAGNI):** direct URLs + one open server protocol in
1.0. No casting/server mode, no Plex, no internet-radio directory
browsing, no UPnP/DLNA discovery. Those are post-1.0 conversations.

### 6.1 Source abstraction (refactor first, behavior unchanged)

- [ ] Replace `AudioDecoder::open(&Path)` (opens a `File` directly)
  with a `MediaSource` trait: sequential read + optional seek/range
  capability + duration if known. Local file becomes adapter #1.
  Capabilities (seekable? live? duration?) become protocol-visible
  state — a live stream must never pretend to support seek or
  position-restore.
- [ ] `DecodeError` gains transport variants (connect/read/timeout)
  distinct from decode variants, so the UI can say "network stalled"
  vs "file corrupt".

### 6.2 Protocol v2 (lands with Phase 2 auth)

- [ ] `Play` payload becomes a typed source instead of a bare path
  string: `Local(path) | RemoteUrl(url) | ServerItem { server_id, item_id }`.
  Frame bounds from v1 carry over (32 KiB is plenty for URLs/IDs).
- [ ] **Credentials never traverse IPC, redb, TOML, or logs.** The
  Model resolves a short-lived pre-authorized URL (or an in-process
  credential handle) internally; Playback receives only what it needs
  to fetch, for this one play.
- [ ] New `Buffering` playback state; status becomes structured
  (Phase 2): source kind, display title (track/stream name), error
  kind — no raw URLs with tokens in status output.

### 6.3 Streaming pipeline

- [ ] Byte-buffer stage *before* decode. Today's 65,536-sample ring
  (~0.7 s stereo) is far too small for network jitter. Add a bounded
  byte buffer (start ~8–16 MiB, hard cap = backpressure policy) fed by
  a reader thread; decoder pulls from it; ring/CPAL unchanged.
- [ ] Reader honors cancellation: `stop` aborts an in-flight request
  promptly (no waiting out TCP timeouts to go quiet).
- [ ] Stall policy: underrun events counted and surfaced in status;
  producer pauses on buffer-full, never the audio callback.
- [ ] HTTPS via rustls, validation fail-closed: no downgrade to http,
  ≤5 redirects, redirects to non-http(s) rejected, connect/read/total
  timeouts, bounded retry with backoff + Range resume for seekable
  sources. Never trust `Content-Type` — Symphonia probes bytes.
- [ ] ICY/Shoutcast metadata (stream title) mapped to track display
  title when present.

### 6.4 Server adapter (exactly one for 1.0)

- [ ] **OpenSubsonic/Subsonic API** (Navidrome/Gonic-compatible):
  `ping`, `search2`, stream endpoint by item ID. Stable track ID =
  `server_id:item_id`. Rationale: open protocol, token auth
  (token+salt), no vendor SDK, self-hostable — matches osno2's ethos.
- [ ] Server definitions in the (future, wired-up) `config.toml`
  `[[servers]]` list; **secrets in the OS keyring** (DPAPI on Windows
  via `keyring` crate), referenced by ID only in config/redb.
- [ ] Jellyfin/Plex: explicitly deferred post-1.0 (auth models differ;
  revisit only with demand).

### 6.5 UX honesty

- [ ] Status pane shows source kind + buffering/error reason; CLI
  `osno2 play https://…` works from the shell like a local path.
- [ ] Startup restore: only for seekable local/server items, always
  paused (existing invariant); live URLs never auto-reconnect.
- [ ] Errors are typed and actionable in CLI output
  (`network timeout`, `http 404`, `tls verification failed`,
  `decode failed`) — exit code stays 1 for all runtime failures.

### 6.6 Tests

- [ ] Local HTTP fixture server in tests: range requests, chunked
  encoding, slow-drip stall, redirect loop, bad-TLS endpoint.
- [ ] Slow-drip test proving the byte buffer stays bounded.
- [ ] No-credential-material test: grep-able assertion that session
  DB/config/logs contain no server secrets (fixture server token).

### Phase 3 exit gate (1.0.0)

Play a Navidrome track, an Icecast stream, and a direct HTTPS file
end-to-end in the real session; airplane-mode local playback
unaffected; stop during buffering goes quiet immediately; no secret
material in any persisted file.

---

## 7. Explicitly deferred (post-1.0, do not build early)

- [ ] Casting/server mode (DLNA/AirPlay/Snapcast), Plex/Jellyfin adapters
- [ ] Embedding osno2 as a pane inside the user's existing WezTerm
- [ ] Focusing an already-running session on second launch
- [ ] Shell completions (`clap_complete`) and man pages (`clap_mangen`)
- [ ] `osno2 status --json` (folds into Phase 2 structured status)
- [ ] Library scanning/watching UI beyond the M6 design (the `notify`
  dependency is reserved for exactly this), playlists, visualizer
  (`rustfft` reserved), theming (`opaline` reserved)
- [ ] Unix process-group containment parity in `platform/unix.rs`
  (structure is ready; behavior today matches the original stub)

---

## 8. Verification habits for every phase

```powershell
cargo fmt --all -- --check
cargo clippy --all-targets
cargo test --all-targets
```

Plus the phase exit gates above, executed live (not just unit-tested)
for anything touching WezTerm, audio hardware, or the process tree —
the 2026-12-21 smoke test is the template.
