# Deprecated code — quarantined, not built

Everything under `legacy-worker/` is the pre-alpha terminal design
(embedded PTY/VT100 shell emulation in `worker.rs`, plus the `core/`, `ui/`,
`library/`, `audio/`, `tty/`, and `fs/` modules that supported it).

It was moved here out of `src/` so Cargo never compiles it: nothing in
`src/main.rs` or `src/lib.rs` references it, and the crates only it used
(`tokio`, `portable-pty`, `vt100`, …) have been removed from `Cargo.toml`.
The files are preserved verbatim for reference only — they will not build
as-is (their internal `crate::` paths and dependencies are gone).

Recovery: the pre-quarantine tree is tagged `archive/legacy-worker` in git,
and this directory's own history preserves every file's blame.
To ever revive a piece (e.g. metadata extraction in
`legacy-worker/library/scanner.rs`), copy it back into `src/` deliberately
rather than re-enabling the folder wholesale.
