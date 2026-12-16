use std::{
    env, io,
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use osno2::alpha::{
    ipc::{request_command, request_status},
    model::{MODEL_SERVICE_NAME, PLAYBACK_SERVICE_NAME},
    protocol::{Command as AlphaCommand, Request},
};

const SERVICE_START_TIMEOUT: Duration = Duration::from_secs(8);
const SERVICE_STOP_GRACE: Duration = Duration::from_secs(2);

#[cfg(windows)]
struct ProcessJob {
    handle: windows::Win32::Foundation::HANDLE,
}

#[cfg(not(windows))]
struct ProcessJob;

#[cfg(windows)]
impl ProcessJob {
    fn new() -> io::Result<Self> {
        use windows::Win32::{
            Foundation::CloseHandle,
            System::JobObjects::{
                CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
                SetInformationJobObject,
            },
        };

        let handle = unsafe { CreateJobObjectW(None, None) }
            .map_err(|error| io::Error::other(error.to_string()))?;
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if let Err(error) = unsafe {
            SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const _,
                std::mem::size_of_val(&info) as u32,
            )
        } {
            let _ = unsafe { CloseHandle(handle) };
            return Err(io::Error::other(error.to_string()));
        }

        Ok(Self { handle })
    }

    fn assign(&self, child: &Child) -> io::Result<()> {
        use windows::Win32::System::{
            JobObjects::AssignProcessToJobObject,
            Threading::{OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE},
        };

        let process =
            unsafe { OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, false, child.id()) }
                .map_err(|error| io::Error::other(error.to_string()))?;
        let assign_result = unsafe { AssignProcessToJobObject(self.handle, process) };
        let close_result = unsafe { windows::Win32::Foundation::CloseHandle(process) };
        assign_result.map_err(|error| io::Error::other(error.to_string()))?;
        close_result.map_err(|error| io::Error::other(error.to_string()))
    }
}

#[cfg(windows)]
impl Drop for ProcessJob {
    fn drop(&mut self) {
        let _ = unsafe { windows::Win32::Foundation::CloseHandle(self.handle) };
    }
}

#[cfg(not(windows))]
impl ProcessJob {
    fn new() -> io::Result<Self> {
        Ok(Self)
    }

    fn assign(&self, _child: &Child) -> io::Result<()> {
        Ok(())
    }
}

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let current_exe = env::current_exe()?;
    let job = ProcessJob::new()?;
    let paths = osno2::config::paths::AppPaths::resolve();
    seed_wezterm_config(&paths.wezterm_config())?;
    let wezterm_path = which::which("wezterm").map_err(|error| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!("WezTerm was not found on PATH ({error}); install WezTerm to launch osno2"),
        )
    })?;

    let mut playback = ServiceProcess::spawn(&current_exe, &job, |command| {
        command.args(["--alpha-playback", "--alpha-service", PLAYBACK_SERVICE_NAME]);
    })?;
    let mut model = ServiceProcess::spawn(&current_exe, &job, |command| {
        command
            .args([
                "--alpha-model",
                "--alpha-service",
                MODEL_SERVICE_NAME,
                "--alpha-playback-service",
                PLAYBACK_SERVICE_NAME,
                "--alpha-database",
            ])
            .arg(paths._index_db());
    })?;

    wait_for_services(&mut model, &mut playback)?;
    let terminal_result =
        launch_wezterm(&wezterm_path, &current_exe, &paths.wezterm_config(), &job);
    stop_services(&mut model, &mut playback);
    terminal_result
}

struct ServiceProcess {
    child: Option<Child>,
}

impl ServiceProcess {
    fn spawn<F>(program: &Path, job: &ProcessJob, configure: F) -> io::Result<Self>
    where
        F: FnOnce(&mut Command),
    {
        let mut command = Command::new(program);
        configure(&mut command);
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()?;
        if let Err(error) = job.assign(&child) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
        Ok(Self { child: Some(child) })
    }

    fn is_running(&mut self) -> io::Result<bool> {
        Ok(self
            .child
            .as_mut()
            .expect("child is present")
            .try_wait()?
            .is_none())
    }

    fn stop(&mut self, grace: Duration) {
        let Some(child) = &mut self.child else {
            return;
        };
        let deadline = Instant::now() + grace;
        loop {
            if child.try_wait().ok().flatten().is_some() {
                return;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for ServiceProcess {
    fn drop(&mut self) {
        self.stop(Duration::ZERO);
    }
}

fn wait_for_services(
    model: &mut ServiceProcess,
    playback: &mut ServiceProcess,
) -> Result<(), Box<dyn std::error::Error>> {
    let deadline = Instant::now() + SERVICE_START_TIMEOUT;

    loop {
        if !playback.is_running()? {
            return Err(io::Error::other("Playback service exited during startup").into());
        }
        if !model.is_running()? {
            return Err(io::Error::other("Model service exited during startup").into());
        }

        let last_error = match request_status(
            MODEL_SERVICE_NAME,
            next_request_id(),
            Duration::from_millis(150),
        ) {
            Ok(response) => match response.result {
                Ok(_) => return Ok(()),
                Err(error) => error,
            },
            Err(error) => error.to_string(),
        };

        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("osno2 services did not become ready: {last_error}"),
            )
            .into());
        }
        thread::sleep(Duration::from_millis(30));
    }
}

fn stop_services(model: &mut ServiceProcess, playback: &mut ServiceProcess) {
    let _ = request_command(
        MODEL_SERVICE_NAME,
        Request {
            request_id: next_request_id(),
            command: AlphaCommand::Shutdown,
        },
        SERVICE_STOP_GRACE,
    );
    model.stop(SERVICE_STOP_GRACE);

    let _ = request_command(
        PLAYBACK_SERVICE_NAME,
        Request {
            request_id: next_request_id(),
            command: AlphaCommand::Shutdown,
        },
        SERVICE_STOP_GRACE,
    );
    playback.stop(SERVICE_STOP_GRACE);
}

fn next_request_id() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as u64
}

fn launch_wezterm(
    wezterm_path: &Path,
    current_exe: &Path,
    config_path: &Path,
    job: &ProcessJob,
) -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(target_os = "windows")]
    {
        let args: &[&std::ffi::OsStr] = &[
            std::ffi::OsStr::new("--config-file"),
            config_path.as_os_str(),
            std::ffi::OsStr::new("start"),
            std::ffi::OsStr::new("--no-auto-connect"),
            std::ffi::OsStr::new("--"),
            current_exe.as_os_str(),
            std::ffi::OsStr::new("--alpha-ui"),
        ];
        spawn_supervised(wezterm_path, args, job)?;
    }

    #[cfg(not(target_os = "windows"))]
    {
        let _ = job;
        spawn_wezterm(wezterm_path, current_exe, config_path)?;
    }

    Ok(())
}

fn seed_wezterm_config(dest: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {
    const MANAGED_MARKER: &str = "-- osno2-managed-wezterm-config:v1";
    let lua = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/wezterm.lua"));

    if dest.exists() {
        let current = std::fs::read_to_string(dest)?;
        if !current.starts_with(MANAGED_MARKER) {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!(
                    "refusing to overwrite a non-osno2 WezTerm config at {}; remove or rename it to let osno2 create its dedicated config",
                    dest.display()
                ),
            )
            .into());
        }
        if current != lua {
            std::fs::write(dest, lua)?;
        }
        return Ok(());
    }

    // Embedded at compile time -- no external file dependency at runtime.
    std::fs::write(dest, lua)?;
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn spawn_wezterm(
    wezterm_path: &Path,
    current_exe: &Path,
    config_path: &Path,
) -> Result<(), Box<dyn std::error::Error>> {
    let status = Command::new(wezterm_path)
        .arg("--config-file")
        .arg(config_path)
        .arg("start")
        .arg("--no-auto-connect")
        .arg("--")
        .arg(current_exe)
        .arg("--alpha-ui")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?
        .wait()?;
    if !status.success() {
        return Err(io::Error::other(format!("WezTerm exited with {status}")).into());
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn spawn_supervised(
    program: &std::path::Path,
    args: &[&std::ffi::OsStr],
    job: &ProcessJob,
) -> windows::core::Result<()> {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::JobObjects::AssignProcessToJobObject;
    use windows::Win32::System::Threading::{
        CREATE_SUSPENDED, CreateProcessW, INFINITE, PROCESS_INFORMATION, ResumeThread,
        STARTUPINFOW, TerminateProcess, WaitForSingleObject,
    };
    use windows::core::PWSTR;

    let mut cmdline: Vec<u16> = build_command_line(program, args)
        .encode_utf16()
        .chain(Some(0))
        .collect();

    let startup_info = STARTUPINFOW {
        cb: std::mem::size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut process_info = PROCESS_INFORMATION::default();

    let result = unsafe {
        (|| -> windows::core::Result<()> {
            CreateProcessW(
                None,
                Some(PWSTR(cmdline.as_mut_ptr())),
                None,
                None,
                false,
                CREATE_SUSPENDED,
                None,
                None,
                &startup_info,
                &mut process_info,
            )?;

            // Keep the process suspended until it is assigned to the shared
            // kill-on-close job used by Model and Playback.
            AssignProcessToJobObject(job.handle, process_info.hProcess)?;
            if ResumeThread(process_info.hThread) == u32::MAX {
                return Err(windows::core::Error::from_thread());
            }
            CloseHandle(process_info.hThread)?;
            process_info.hThread = HANDLE::default();

            WaitForSingleObject(process_info.hProcess, INFINITE);
            CloseHandle(process_info.hProcess)?;
            process_info.hProcess = HANDLE::default();
            Ok(())
        })()
    };

    if result.is_err() {
        unsafe {
            if !process_info.hProcess.is_invalid() {
                let _ = TerminateProcess(process_info.hProcess, 1);
                let _ = CloseHandle(process_info.hProcess);
            }
            if !process_info.hThread.is_invalid() {
                let _ = CloseHandle(process_info.hThread);
            }
        }
    }

    result
}

fn build_command_line(program: &std::path::Path, args: &[&std::ffi::OsStr]) -> String {
    fn quote(s: &std::ffi::OsStr) -> String {
        let s = s.to_string_lossy();
        if s.is_empty() || s.contains(' ') || s.contains('"') {
            format!("\"{}\"", s.replace('"', "\\\""))
        } else {
            s.into_owned()
        }
    }

    let mut out = quote(program.as_os_str());
    for arg in args {
        out.push(' ');
        out.push_str(&quote(arg));
    }
    out
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        path::PathBuf,
        time::{SystemTime, UNIX_EPOCH},
    };

    use super::seed_wezterm_config;

    struct TempDirectory(PathBuf);

    impl TempDirectory {
        fn new() -> Self {
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "osno2-wezterm-config-{}-{nonce}",
                std::process::id()
            ));
            fs::create_dir_all(&path).expect("create temporary config directory");
            Self(path)
        }
    }

    impl Drop for TempDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn seeds_and_refreshes_only_osno2_managed_config_files() {
        let temp_dir = TempDirectory::new();
        let config = temp_dir.0.join("wezterm-osno2.lua");
        fs::write(&config, "-- osno2-managed-wezterm-config:v1\nold config").unwrap();

        seed_wezterm_config(&config).unwrap();

        assert_eq!(
            fs::read_to_string(config).unwrap(),
            include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/wezterm.lua"))
        );
    }

    #[test]
    fn does_not_overwrite_an_unmanaged_config_file() {
        let temp_dir = TempDirectory::new();
        let config = temp_dir.0.join("wezterm-osno2.lua");
        fs::write(&config, "return { font_size = 15 }").unwrap();

        assert!(seed_wezterm_config(&config).is_err());
        assert_eq!(
            fs::read_to_string(config).unwrap(),
            "return { font_size = 15 }"
        );
    }
}
