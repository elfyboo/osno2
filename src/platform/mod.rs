//! Platform-specific process supervision.
//!
//! The only place OS-specific process code lives. The launcher talks to
//! the platform-neutral `SupervisedProcessGroup` API; everything unsafe
//! or `cfg`-gated is confined to the per-platform implementation module
//! (`windows.rs` on Windows, `unix.rs` elsewhere). Adding true Unix
//! process-group containment later means filling in `unix.rs`, not
//! touching the launcher.

use std::{ffi::OsStr, io, path::Path, process::Child};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as implementation;

#[cfg(not(windows))]
mod unix;
#[cfg(not(windows))]
use unix as implementation;

/// A group of child processes whose lifetime is bound to this handle:
/// dropping it (or the launcher exiting) must not leave orphans behind.
pub struct SupervisedProcessGroup {
    platform_implementation: implementation::SupervisedProcessGroup,
}

impl SupervisedProcessGroup {
    pub fn new() -> io::Result<Self> {
        Ok(Self {
            platform_implementation: implementation::SupervisedProcessGroup::new()?,
        })
    }

    /// Assigns an already-spawned child to the group.
    pub fn assign_child(&self, child: &Child) -> io::Result<()> {
        self.platform_implementation.assign_child(child)
    }

    /// Spawns a program inside the group and waits for it to exit.
    pub fn spawn_and_wait_for_exit(&self, program: &Path, args: &[&OsStr]) -> io::Result<()> {
        self.platform_implementation
            .spawn_and_wait_for_exit(program, args)
    }
}
