//! Session supervisor: owns one osno2 session's process tree.
//!
//! Resolves paths, creates the session directories, seeds the
//! osno2-managed WezTerm config, spawns the Model and Playback
//! services, waits for readiness, then launches a dedicated WezTerm
//! window running the status UI over a native shell. On Windows all
//! children (including WezTerm itself) are assigned to a kill-on-close
//! Job Object before being resumed, so closing the terminal session
//! can never leave orphaned osno2 processes behind.

use std::{
    env, io,
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use crate::platform::{SessionLock, SupervisedProcessGroup};

use osno2::alpha::{
    ipc::{next_request_id, request_command, request_status},
    model::{MODEL_SERVICE_NAME, PLAYBACK_SERVICE_NAME},
    protocol::{Command as AlphaCommand, Request},
};

const SERVICE_START_TIMEOUT: Duration = Duration::from_secs(8);
const SERVICE_STOP_GRACE: Duration = Duration::from_secs(2);

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let current_exe = env::current_exe()?;
    let process_group = SupervisedProcessGroup::new()?;
    let paths = osno2::config::paths::AppPaths::resolve()?;
    paths.ensure_directories_exist()?;
    // Single-session policy: exactly one session per config tree. The
    // lock is taken before anything else session-shaped happens — in
    // particular before clearing the IPC runtime directory below — so a
    // second launch fails fast instead of wiping a live session's
    // runtime files or spawning competing Model/Playback processes.
    let _session_lock = SessionLock::try_acquire(&paths.session_lock_file())?;
    // Start each session with a clean IPC runtime directory. A previous
    // session that ended without cleanup (crash, kill) leaves stale
    // iceoryx2 node/service files behind; removing them here, before any
    // osno2 process exists, avoids dead-node cleanup races entirely.
    match std::fs::remove_dir_all(paths.ipc_runtime_dir()) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(io::Error::new(
                error.kind(),
                format!(
                    "failed to clear stale IPC runtime directory {}: {error}",
                    paths.ipc_runtime_dir().display()
                ),
            )
            .into());
        }
    }
    paths.ensure_directories_exist()?;
    seed_wezterm_config(&paths.wezterm_config())?;
    let wezterm_path = which::which("wezterm").map_err(|error| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!("WezTerm was not found on PATH ({error}); install WezTerm to launch osno2"),
        )
    })?;

    let mut playback = ServiceProcess::spawn(&current_exe, &process_group, |command| {
        command.args(["--alpha-playback", "--alpha-service", PLAYBACK_SERVICE_NAME]);
    })?;
    let mut model = ServiceProcess::spawn(&current_exe, &process_group, |command| {
        command
            .args([
                "--alpha-model",
                "--alpha-service",
                MODEL_SERVICE_NAME,
                "--alpha-playback-service",
                PLAYBACK_SERVICE_NAME,
                "--alpha-database",
            ])
            .arg(paths.index_db());
    })?;

    wait_for_services(&mut model, &mut playback)?;
    let terminal_result = launch_wezterm(
        &wezterm_path,
        &current_exe,
        &paths.wezterm_config(),
        &process_group,
    );
    stop_services(&mut model, &mut playback);
    terminal_result
}

struct ServiceProcess {
    child: Option<Child>,
}

impl ServiceProcess {
    fn spawn<F>(
        program: &Path,
        process_group: &SupervisedProcessGroup,
        configure: F,
    ) -> io::Result<Self>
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
        if let Err(error) = process_group.assign_child(&child) {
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

fn launch_wezterm(
    wezterm_path: &Path,
    current_exe: &Path,
    config_path: &Path,
    process_group: &SupervisedProcessGroup,
) -> Result<(), Box<dyn std::error::Error>> {
    let args: &[&std::ffi::OsStr] = &[
        std::ffi::OsStr::new("--config-file"),
        config_path.as_os_str(),
        std::ffi::OsStr::new("start"),
        std::ffi::OsStr::new("--no-auto-connect"),
        std::ffi::OsStr::new("--"),
        current_exe.as_os_str(),
        std::ffi::OsStr::new("--alpha-ui"),
    ];
    process_group.spawn_and_wait_for_exit(wezterm_path, args)?;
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

#[cfg(test)]
mod tests {
    use std::fs;

    use osno2::testing::TempDirectory;

    use super::seed_wezterm_config;

    #[test]
    fn seeds_and_refreshes_only_osno2_managed_config_files() {
        let temp_dir = TempDirectory::new();
        let config = temp_dir.path().join("wezterm-osno2.lua");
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
        let config = temp_dir.path().join("wezterm-osno2.lua");
        fs::write(&config, "return { font_size = 15 }").unwrap();

        assert!(seed_wezterm_config(&config).is_err());
        assert_eq!(
            fs::read_to_string(config).unwrap(),
            "return { font_size = 15 }"
        );
    }
}
