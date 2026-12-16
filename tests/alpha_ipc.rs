use std::{
    fs,
    io::{BufRead, BufReader},
    path::PathBuf,
    process::{Child, Command, ExitStatus, Output, Stdio},
    sync::{Mutex, mpsc},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use osno2::alpha::{
    ipc::request_command,
    protocol::{Command as AlphaCommand, Request, Response},
};

static IPC_RUNTIME_TEST_LOCK: Mutex<()> = Mutex::new(());

struct ChildGuard(Option<Child>);

impl ChildGuard {
    fn child_mut(&mut self) -> &mut Child {
        self.0.as_mut().expect("child already consumed")
    }

    fn wait_with_output(&mut self) -> Output {
        self.0
            .take()
            .expect("child already consumed")
            .wait_with_output()
            .expect("collect child output")
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(child) = &mut self.0 {
            if child.try_wait().ok().flatten().is_none() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
}

fn unique_service_name() -> String {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!("osno2/test/{}/{}", std::process::id(), nonce)
}

struct TempDirectory(PathBuf);

impl TempDirectory {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "osno2-alpha-ipc-{}",
            unique_service_name().replace('/', "-")
        ));
        fs::create_dir_all(&path).expect("create temporary IPC database directory");
        Self(path)
    }
}

impl Drop for TempDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn cli_binary_receives_model_status_and_exits() {
    let _runtime_guard = IPC_RUNTIME_TEST_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let service_name = unique_service_name();
    let mut model = ChildGuard(Some(
        Command::new(env!("CARGO_BIN_EXE_osno2"))
            .arg("--alpha-model-once")
            .arg("--alpha-service")
            .arg(&service_name)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start Model process"),
    ));

    let model_stdout = model
        .child_mut()
        .stdout
        .take()
        .expect("capture Model stdout");
    let (ready_tx, ready_rx) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let mut line = String::new();
        let _ = BufReader::new(model_stdout).read_line(&mut line);
        let _ = ready_tx.send(line);
    });
    let ready = ready_rx
        .recv_timeout(Duration::from_secs(8))
        .expect("Model did not become ready in time");
    assert_eq!(ready.trim(), "READY");

    let mut cli = ChildGuard(Some(
        Command::new(env!("CARGO_BIN_EXE_osno2"))
            .arg("--alpha-status")
            .arg("--alpha-service")
            .arg(&service_name)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start status CLI process"),
    ));
    let cli_status = wait_for_child(cli.child_mut(), Duration::from_secs(4));
    let cli_output = cli.wait_with_output();
    assert!(
        cli_status.success(),
        "CLI stderr: {}",
        String::from_utf8_lossy(&cli_output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&cli_output.stdout).trim(),
        "model=ready"
    );

    let model_status = wait_for_child(model.child_mut(), Duration::from_secs(3));
    assert!(model_status.success(), "Model exited with {model_status}");
}

#[test]
fn missing_model_cli_returns_a_clear_error_without_hanging() {
    let _runtime_guard = IPC_RUNTIME_TEST_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut cli = ChildGuard(Some(
        Command::new(env!("CARGO_BIN_EXE_osno2"))
            .arg("--alpha-status")
            .arg("--alpha-service")
            .arg(unique_service_name())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start status CLI process"),
    ));
    let status = wait_for_child(cli.child_mut(), Duration::from_secs(4));
    let output = cli.wait_with_output();

    assert!(!status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("no Model service is available"),
        "unexpected CLI error: {stderr}"
    );
}

#[test]
fn model_and_playback_processes_honor_ui_and_shell_lifecycle_events() {
    let _runtime_guard = IPC_RUNTIME_TEST_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let base_name = unique_service_name();
    let model_name = format!("{base_name}/model");
    let playback_name = format!("{base_name}/playback");
    let temp_dir = TempDirectory::new();

    let mut playback = ChildGuard(Some(
        Command::new(env!("CARGO_BIN_EXE_osno2"))
            .arg("--alpha-playback")
            .arg("--alpha-service")
            .arg(&playback_name)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("start Playback process"),
    ));
    wait_for_ready(playback.child_mut(), "Playback");

    let playback_status = request_command(
        &playback_name,
        Request {
            request_id: 100,
            command: AlphaCommand::Status,
        },
        Duration::from_secs(2),
    )
    .expect("request Playback status");
    assert_eq!(playback_status.result, Ok("state=stopped".to_owned()));

    let mut model = ChildGuard(Some(
        Command::new(env!("CARGO_BIN_EXE_osno2"))
            .arg("--alpha-model")
            .arg("--alpha-service")
            .arg(&model_name)
            .arg("--alpha-playback-service")
            .arg(&playback_name)
            .arg("--alpha-database")
            .arg(temp_dir.0.join("session.redb"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("start Model process"),
    ));
    wait_for_ready(model.child_mut(), "Model");

    let heartbeat = request_command(
        &model_name,
        Request {
            request_id: 101,
            command: AlphaCommand::UiHeartbeat,
        },
        Duration::from_secs(2),
    )
    .expect("send UI heartbeat to Model");
    assert_eq!(
        heartbeat.result,
        Ok("state=stopped;session=running;ui=connected".to_owned())
    );

    let aborted = request_command(
        &model_name,
        Request {
            request_id: 102,
            command: AlphaCommand::ShellAborted,
        },
        Duration::from_secs(2),
    )
    .expect("notify Model that shell exited");
    assert_eq!(
        aborted.result,
        Ok("state=stopped;session=aborted;ui=connected".to_owned())
    );

    let snapshot = request_command(
        &model_name,
        Request {
            request_id: 103,
            command: AlphaCommand::UiHeartbeat,
        },
        Duration::from_secs(2),
    )
    .expect("request status after shell exit");
    assert_eq!(
        snapshot,
        Response::success(103, "state=stopped;session=aborted;ui=connected")
    );

    let shutdown = request_command(
        &model_name,
        Request {
            request_id: 104,
            command: AlphaCommand::Shutdown,
        },
        Duration::from_secs(2),
    )
    .expect("shut down Model and Playback");
    assert!(shutdown.result.is_ok());
    assert!(wait_for_child(model.child_mut(), Duration::from_secs(4)).success());
    assert!(wait_for_child(playback.child_mut(), Duration::from_secs(4)).success());
}

fn wait_for_ready(child: &mut Child, service: &str) {
    let stdout = child.stdout.take().expect("capture service stdout");
    let (ready_tx, ready_rx) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let mut line = String::new();
        let _ = BufReader::new(stdout).read_line(&mut line);
        let _ = ready_tx.send(line);
    });
    let ready = ready_rx
        .recv_timeout(Duration::from_secs(8))
        .unwrap_or_else(|_| panic!("{service} service did not become ready in time"));
    assert_eq!(
        ready.trim(),
        "READY",
        "unexpected {service} readiness output"
    );
}

fn wait_for_child(child: &mut Child, timeout: Duration) -> ExitStatus {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait().expect("check child process status") {
            return status;
        }
        assert!(
            Instant::now() < deadline,
            "child process did not exit in time"
        );
        thread::sleep(Duration::from_millis(10));
    }
}
