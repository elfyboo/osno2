//! Windows process supervision via a kill-on-close Job Object.
//!
//! All raw Win32 in osno2 lives here, behind the `windows` crate
//! (windows-rs). Children are assigned to the job before they run:
//! services via `assign_child`, and WezTerm via a suspended
//! `CreateProcessW` in `spawn_and_wait_for_exit`. Closing the last
//! job handle (launcher exit) terminates the whole tree.

use std::{ffi::OsStr, io, path::Path, process::Child};

use windows::Win32::{
    Foundation::{CloseHandle, HANDLE},
    System::{
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        },
        Threading::{
            CREATE_SUSPENDED, CreateProcessW, INFINITE, OpenProcess, PROCESS_INFORMATION,
            PROCESS_SET_QUOTA, PROCESS_TERMINATE, ResumeThread, STARTUPINFOW, TerminateProcess,
            WaitForSingleObject,
        },
    },
};

use windows::core::{Error as WindowsError, PWSTR};

pub struct SupervisedProcessGroup {
    job_handle: HANDLE,
}

impl SupervisedProcessGroup {
    pub fn new() -> io::Result<Self> {
        let job_handle = unsafe { CreateJobObjectW(None, None) }
            .map_err(|error| io::Error::other(error.to_string()))?;
        let mut limit_information = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limit_information.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if let Err(error) = unsafe {
            SetInformationJobObject(
                job_handle,
                JobObjectExtendedLimitInformation,
                &limit_information as *const _ as *const _,
                std::mem::size_of_val(&limit_information) as u32,
            )
        } {
            let _ = unsafe { CloseHandle(job_handle) };
            return Err(io::Error::other(error.to_string()));
        }
        Ok(Self { job_handle })
    }

    pub fn assign_child(&self, child: &Child) -> io::Result<()> {
        let process_handle =
            unsafe { OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, false, child.id()) }
                .map_err(|error| io::Error::other(error.to_string()))?;
        let assign_result = unsafe { AssignProcessToJobObject(self.job_handle, process_handle) };
        let close_result = unsafe { CloseHandle(process_handle) };
        assign_result.map_err(|error| io::Error::other(error.to_string()))?;
        close_result.map_err(|error| io::Error::other(error.to_string()))
    }

    pub fn spawn_and_wait_for_exit(&self, program: &Path, args: &[&OsStr]) -> io::Result<()> {
        self.spawn_suspended_and_resume(program, args)
            .map_err(|error| io::Error::other(error.to_string()))
    }

    fn spawn_suspended_and_resume(
        &self,
        program: &Path,
        args: &[&OsStr],
    ) -> windows::core::Result<()> {
        let mut command_line: Vec<u16> = build_command_line(program, args)
            .encode_utf16()
            .chain(Some(0))
            .collect();

        let startup_info = STARTUPINFOW {
            cb: std::mem::size_of::<STARTUPINFOW>() as u32,
            ..Default::default()
        };
        let mut process_information = PROCESS_INFORMATION::default();

        let spawn_result = unsafe {
            (|| -> windows::core::Result<()> {
                CreateProcessW(
                    None,
                    Some(PWSTR(command_line.as_mut_ptr())),
                    None,
                    None,
                    false,
                    CREATE_SUSPENDED,
                    None,
                    None,
                    &startup_info,
                    &mut process_information,
                )?;

                // Keep the process suspended until it is assigned to the
                // job, so it can never escape supervision by exiting (or
                // spawning) before assignment.
                AssignProcessToJobObject(self.job_handle, process_information.hProcess)?;
                if ResumeThread(process_information.hThread) == u32::MAX {
                    return Err(WindowsError::from_thread());
                }
                CloseHandle(process_information.hThread)?;
                process_information.hThread = HANDLE::default();

                WaitForSingleObject(process_information.hProcess, INFINITE);
                CloseHandle(process_information.hProcess)?;
                process_information.hProcess = HANDLE::default();
                Ok(())
            })()
        };

        if spawn_result.is_err() {
            unsafe {
                if !process_information.hProcess.is_invalid() {
                    let _ = TerminateProcess(process_information.hProcess, 1);
                    let _ = CloseHandle(process_information.hProcess);
                }
                if !process_information.hThread.is_invalid() {
                    let _ = CloseHandle(process_information.hThread);
                }
            }
        }

        spawn_result
    }
}

impl Drop for SupervisedProcessGroup {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.job_handle) };
    }
}

/// Builds a single Windows command-line string from a program and args,
/// quoting any argument that is empty or contains a space or quote.
fn build_command_line(program: &Path, args: &[&OsStr]) -> String {
    fn quote_argument(argument: &OsStr) -> String {
        let argument = argument.to_string_lossy();
        if argument.is_empty() || argument.contains(' ') || argument.contains('"') {
            format!("\"{}\"", argument.replace('"', "\\\""))
        } else {
            argument.into_owned()
        }
    }

    let mut command_line = quote_argument(program.as_os_str());
    for argument in args {
        command_line.push(' ');
        command_line.push_str(&quote_argument(argument));
    }
    command_line
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::build_command_line;

    #[test]
    fn quotes_arguments_containing_spaces_or_quotes() {
        let command_line = build_command_line(
            Path::new(r"C:\Program Files\osno2.exe"),
            &[
                std::ffi::OsStr::new("--config-file"),
                std::ffi::OsStr::new(r"C:\Users\A B\cfg.lua"),
            ],
        );

        assert_eq!(
            command_line,
            r#""C:\Program Files\osno2.exe" --config-file "C:\Users\A B\cfg.lua""#
        );
    }
}
