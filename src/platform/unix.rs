//! Unix process supervision: plain spawn-and-wait.
//!
//! There is no kill-on-close group primitive wired up yet, so this is
//! intentionally the former launcher stub: assignment is a no-op and
//! spawned programs are waited on directly with stdio nulled. True
//! containment (own session/group via `setsid`, group kill on drop)
//! belongs here when Unix support becomes a real target.

use std::{
    ffi::OsStr,
    io,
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
