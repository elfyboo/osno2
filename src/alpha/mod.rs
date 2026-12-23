//! The alpha playback pipeline: one executable, several processes.
//!
//! `model` is the single state/persistence authority; `playback` owns
//! decoding (`decoder`) and the audio device (`output`); `ipc` + `protocol`
//! carry bounded, versioned frames between processes over iceoryx2;
//! `cli` is the shell-facing command client; the passive status pane
//! lives in the top-level `ui` module. Processes fail closed: a lost UI lease or an exited shell stops
//! playback, and reported state only ever comes from the Playback process.

pub mod cli;
pub mod decoder;
pub mod ipc;
pub mod model;
pub mod output;
pub mod playback;
pub mod protocol;
pub mod runtime;
pub mod spectrum;
pub mod state;
pub mod store;
