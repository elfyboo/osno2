//! osno2 library surface shared by the binary's process roles.
//!
//! Only the alpha playback pipeline (`alpha`) and platform path resolution
//! (`config`) are part of the live product. The binary in `main.rs` is a
//! thin role dispatcher: launcher, Model service, Playback service, status
//! UI, and the shell-facing CLI are all the same executable invoked with
//! different hidden flags, communicating over iceoryx2 (see `alpha::ipc`).

pub mod alpha;
pub mod config;
pub mod ui;

/// Test-only helpers, shared by unit tests in this crate, tests in the
/// binary crate, and integration tests. Not part of the product surface.
#[doc(hidden)]
pub mod testing;
