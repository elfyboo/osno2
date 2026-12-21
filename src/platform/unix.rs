//! Unix process supervision: plain spawn-and-wait.
//!
//! There is no kill-on-close group primitive wired up yet, so this is
//! intentionally the former launcher stub: assignment is a no-op and
//! spawned programs are waited on directly with stdio nulled. True
//! containment (own session/group via `setsid`, group kill on drop)
//! belongs here when Unix support becomes a real target.

use std::{
    ffi::OsStr,
    fs::{File, OpenOptions},
    io,
    os::unix::io::AsRawFd,
    path::Path,
    process::{Child, Command, Stdio},
};

pub struct SupervisedProcessGroup;

impl SupervisedProcessGroup {
    pub fn new() -> io::Result<Self> {
        Ok(Self)
    }

    pub fn assign_child(&self, _child: &Child) -> io::Result<()> {
        Ok(())
    }

    pub fn spawn_and_wait_for_exit(&self, program: &Path, args: &[&OsStr]) -> io::Result<()> {
        let status = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?
            .wait()?;
        if !status.success() {
            return Err(io::Error::other(format!(
                "supervised program {} exited with {status}",
                program.display()
            )));
        }
        Ok(())
    }
}

/// Unix single-session lock: an exclusive non-blocking `flock` on the
/// lock file. The kernel releases it when the holding process exits,
/// however it exits — no stale locks.
#[derive(Debug)]
pub struct SessionLock {
    lock_file: File,
}

impl SessionLock {
    pub fn try_acquire(lock_file_path: &Path) -> io::Result<Self> {
        let lock_file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_file_path)?;
        let flock_result =
            unsafe { libc::flock(lock_file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if flock_result != 0 {
            let lock_error = io::Error::last_os_error();
            if lock_error.raw_os_error() == Some(libc::EWOULDBLOCK) {
                return Err(super::session_already_running_error());
            }
            return Err(io::Error::new(
                lock_error.kind(),
                format!(
                    "failed to lock the osno2 session file {}: {lock_error}",
                    lock_file_path.display()
                ),
            ));
        }
        Ok(Self { lock_file })
    }
}

impl Drop for SessionLock {
    fn drop(&mut self) {
        let _ = unsafe { libc::flock(self.lock_file.as_raw_fd(), libc::LOCK_UN) };
    }
}

#[cfg(test)]
mod tests {
    use std::io::ErrorKind;

    use super::SessionLock;
    use osno2::testing::TempDirectory;

    #[test]
    fn second_session_lock_is_rejected_until_the_first_is_released() {
        let temp_directory = TempDirectory::new();
        let lock_file_path = temp_directory.path().join("session.lock");

        let first_lock = SessionLock::try_acquire(&lock_file_path).expect("first lock acquires");
        let second_acquire = SessionLock::try_acquire(&lock_file_path);

        assert_eq!(
            second_acquire.unwrap_err().kind(),
            ErrorKind::AlreadyExists,
            "a held session lock must reject a second acquire"
        );

        drop(first_lock);
        SessionLock::try_acquire(&lock_file_path).expect("lock re-acquires after release");
    }
}
