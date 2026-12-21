//! Platform-specific process supervision.
//!
//! The only place OS-specific process code lives. The launcher talks to
//! the platform-neutral `SupervisedProcessGroup` API; everything unsafe
//! or `cfg`-gated is confined to the per-platform implementation module
//! (`windows.rs` on Windows, `unix.rs` elsewhere). Adding true Unix
//! process-group containment later means filling in `unix.rs`, not
//! touching the launcher.

use std::{
    ffi::OsStr,
    io::{self, ErrorKind},
    path::Path,
    process::Child,
};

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

/// The single-session lock: at most one osno2 session per user/config tree.
///
/// Acquired by the launcher before it clears the IPC runtime directory or
/// spawns any service, and held for the whole session. A second launcher
/// fails immediately with `ErrorKind::AlreadyExists` instead of starting
/// competing Model/Playback processes (and competing redb writers).
/// Short-lived CLI invocations never take this lock.
pub struct SessionLock {
    // Held for its Drop side effect only — the lock releases when this
    // field drops, which is exactly the point of the type.
    _platform_implementation: implementation::SessionLock,
}

impl SessionLock {
    /// Tries to acquire the session lock identified by `lock_file_path`.
    ///
    /// The path scopes the lock on Unix (the file itself is locked); on
    /// Windows it is hashed into a per-logon named mutex, so different
    /// config trees (e.g. a `dev_env` sandbox and the real config) are
    /// different sessions.
    pub fn try_acquire(lock_file_path: &Path) -> io::Result<Self> {
        Ok(Self {
            _platform_implementation: implementation::SessionLock::try_acquire(lock_file_path)?,
        })
    }
}

/// The one error every platform returns when a session is already alive.
fn session_already_running_error() -> io::Error {
    io::Error::new(
        ErrorKind::AlreadyExists,
        "an osno2 session is already running; close its window before starting another",
    )
}
