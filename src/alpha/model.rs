//! Model service: the single authority for session state and persistence.
//!
//! Validates commands, owns the redb session store, routes playback
//! intents to the Playback service, and reconciles them with the status
//! Playback actually reports. Also owns the UI liveness lease and the
//! shell-abort transition, both of which stop playback. Restored tracks
//! always load paused — startup never resumes output on its own.

use std::{
    error::Error,
    io::Write,
    path::Path,
    thread,
    time::{Duration, Instant},
};

use super::{
    decoder::AudioDecoder,
    ipc::{next_request_id, request_command},
    protocol::{Command, MAX_FRAME_BYTES, Request, Response},
    runtime::create_node,
    state::{PlaybackStatus, SessionState},
    store::{SessionStore, StoreError},
};

pub const MODEL_SERVICE_NAME: &str = "osno2/model";
pub const PLAYBACK_SERVICE_NAME: &str = "osno2/playback";
const PLAYBACK_REQUEST_TIMEOUT: Duration = Duration::from_secs(3);
const PLAYBACK_STATUS_TIMEOUT: Duration = Duration::from_millis(500);
const POLL_INTERVAL: Duration = Duration::from_millis(10);
const UI_LEASE_TIMEOUT: Duration = Duration::from_secs(3);
const UI_STARTUP_GRACE: Duration = Duration::from_secs(15);
const STOP_RETRY_INTERVAL: Duration = Duration::from_millis(250);

type ModelResult<T> = Result<T, Box<dyn Error>>;

pub trait PlaybackClient {
    fn send(&mut self, request: Request) -> Result<Response, String>;

    fn status(&mut self, request_id: u64) -> Result<Response, String> {
        self.send(Request {
            request_id,
            command: Command::Status,
        })
    }
}

pub struct IpcPlaybackClient {
    service_name: String,
}

impl IpcPlaybackClient {
    pub fn new(service_name: impl Into<String>) -> Self {
        Self {
            service_name: service_name.into(),
        }
    }
}

impl PlaybackClient for IpcPlaybackClient {
    fn send(&mut self, request: Request) -> Result<Response, String> {
        request_command(&self.service_name, request, PLAYBACK_REQUEST_TIMEOUT)
            .map_err(|error| error.to_string())
    }

    fn status(&mut self, request_id: u64) -> Result<Response, String> {
        request_command(
            &self.service_name,
            Request {
                request_id,
                command: Command::Status,
            },
            PLAYBACK_STATUS_TIMEOUT,
        )
        .map_err(|error| error.to_string())
    }
}

pub struct ModelController<P: PlaybackClient> {
    state: SessionState,
    store: SessionStore,
    playback: P,
    running: bool,
    started_at: Instant,
    last_ui_heartbeat: Option<Instant>,
    last_stop_attempt: Option<Instant>,
    stop_pending: bool,
    // Latest detail fields reported by the Playback service, forwarded
    // to the UI in every status snapshot (position/duration/metadata).
    last_playback_position_seconds: u64,
    last_playback_duration_seconds: u64,
    last_track_title: Option<String>,
    last_track_artist: Option<String>,
    last_track_album: Option<String>,
}

impl<P: PlaybackClient> ModelController<P> {
    pub fn new(store: SessionStore, playback: P) -> Result<Self, StoreError> {
        let state = store.restore_session()?;
        let mut model = Self {
            state,
            store,
            playback,
            running: true,
            started_at: Instant::now(),
            last_ui_heartbeat: None,
            last_stop_attempt: None,
            stop_pending: false,
            last_playback_position_seconds: 0,
            last_playback_duration_seconds: 0,
            last_track_title: None,
            last_track_artist: None,
            last_track_album: None,
        };
        model.restore_playback_paused();
        Ok(model)
    }

    pub fn state(&self) -> &SessionState {
        &self.state
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    fn restore_playback_paused(&mut self) {
        let Some(path) = self.state.selected_track().map(str::to_owned) else {
            return;
        };

        let result = self
            .send_playback(next_request_id(), Command::LoadPaused { path })
            .and_then(|message| {
                parse_status(&message)
                    .ok_or_else(|| "Playback returned an invalid restore status".to_owned())
            });

        match result {
            Ok(PlaybackStatus::Paused) => self.state.report_playback_status(PlaybackStatus::Paused),
            Ok(status) => {
                self.state.report_playback_status(status);
                if status == PlaybackStatus::Playing {
                    self.stop_pending = true;
                    self.last_stop_attempt = None;
                    self.attempt_pending_stop();
                }
                self.state.playback_request_failed();
            }
            Err(_) => {
                self.state.report_playback_status(PlaybackStatus::Stopped);
                self.state.playback_request_failed();
            }
        }
    }

    /// Runs lease and lifecycle work using an injectable clock for deterministic tests.
    fn tick_at(&mut self, now: Instant) {
        let ui_lease_expired = match self.last_ui_heartbeat {
            Some(last_heartbeat) => {
                now.saturating_duration_since(last_heartbeat) >= UI_LEASE_TIMEOUT
            }
            None => now.saturating_duration_since(self.started_at) >= UI_STARTUP_GRACE,
        };
        if self.state.ui_lease_status() != super::state::UiLeaseStatus::Lost && ui_lease_expired {
            self.state.ui_lease_lost();
            self.stop_pending = true;
            self.last_stop_attempt = None;
        }

        if self.stop_pending
            && self.last_stop_attempt.map_or(true, |last_attempt| {
                now.saturating_duration_since(last_attempt) >= STOP_RETRY_INTERVAL
            })
        {
            self.last_stop_attempt = Some(now);
            self.attempt_pending_stop();
        }
    }

    fn attempt_pending_stop(&mut self) {
        let Ok(message) = self.send_playback(next_request_id(), Command::Stop) else {
            return;
        };
        let Some(status) = parse_status(&message) else {
            return;
        };
        self.state.report_playback_status(status);
        self.stop_pending = status != PlaybackStatus::Stopped;
    }

    pub fn handle_request(&mut self, request: Request) -> Response {
        let request_id = request.request_id;
        let result = match request.command {
            Command::Play { path } => self.play(request_id, path),
            Command::LoadPaused { .. } => {
                Err("LoadPaused is an internal Playback command".to_owned())
            }
            Command::Pause => self.control(request_id, Command::Pause),
            Command::Resume => self.control(request_id, Command::Resume),
            Command::Stop => self.control(request_id, Command::Stop),
            Command::Status => self.status(request_id),
            Command::Shutdown => self.shutdown(request_id),
            Command::UiHeartbeat => self.ui_heartbeat(request_id),
            Command::ShellAborted => self.shell_aborted(request_id),
            Command::Search { .. } => Err("search is not available in this alpha slice".to_owned()),
        };

        match result {
            Ok(message) => Response::success(request_id, message),
            Err(message) => Response::error(request_id, message),
        }
    }

    fn play(&mut self, request_id: u64, path: String) -> Result<String, String> {
        if self.state.shell_status() == super::state::ShellStatus::Aborted {
            return Err("the osno2 shell session has been aborted".to_owned());
        }
        AudioDecoder::open(Path::new(&path)).map_err(|error| error.to_string())?;
        let message = self.send_playback(request_id, Command::Play { path: path.clone() })?;
        let actual_status = parse_status(&message)
            .ok_or_else(|| "Playback returned an invalid status response".to_owned())?;
        if actual_status != PlaybackStatus::Playing {
            self.state.report_playback_status(actual_status);
            self.state.playback_request_failed();
            return Err(format!("Playback did not start; reported {message}"));
        }

        if let Err(error) = self.store.save_last_track(&path) {
            self.stop_pending = true;
            self.last_stop_attempt = None;
            self.attempt_pending_stop();
            self.state.playback_request_failed();
            return Err(format!("could not persist the selected track: {error}"));
        }

        self.state.request_play(path);
        self.state.report_playback_status(actual_status);
        Ok(self.model_status())
    }

    fn control(&mut self, request_id: u64, command: Command) -> Result<String, String> {
        if self.state.shell_status() == super::state::ShellStatus::Aborted
            && !matches!(&command, Command::Stop)
        {
            return Err("the osno2 shell session has been aborted".to_owned());
        }
        let message = self.send_playback(request_id, command.clone())?;
        let actual_status = parse_status(&message)
            .ok_or_else(|| "Playback returned an invalid status response".to_owned())?;

        match command {
            Command::Pause => self.state.request_pause(),
            Command::Resume => self.state.request_resume(),
            Command::Stop => {
                self.state.request_stop();
                self.stop_pending = actual_status != PlaybackStatus::Stopped;
            }
            _ => unreachable!("control is only called for playback controls"),
        }
        self.state.report_playback_status(actual_status);
        Ok(self.model_status())
    }

    fn status(&mut self, request_id: u64) -> Result<String, String> {
        let response = self.playback.status(request_id)?;
        let message = validate_playback_response(request_id, response)?;
        self.record_playback_details(&message);
        let actual_status = parse_status(&message)
            .ok_or_else(|| "Playback returned an invalid status response".to_owned())?;
        self.state.report_playback_status(actual_status);
        Ok(self.model_status())
    }

    fn ui_heartbeat(&mut self, request_id: u64) -> Result<String, String> {
        self.last_ui_heartbeat = Some(Instant::now());
        self.state.ui_lease_restored();
        self.status(request_id)
    }

    fn shell_aborted(&mut self, _request_id: u64) -> Result<String, String> {
        self.state.shell_exited();
        self.stop_pending = true;
        self.last_stop_attempt = None;
        self.attempt_pending_stop();
        Ok(self.model_status())
    }

    fn shutdown(&mut self, request_id: u64) -> Result<String, String> {
        self.running = false;
        self.stop_pending = false;
        let result = self.send_playback(request_id, Command::Shutdown);
        self.state.shell_exited();
        match result {
            Ok(message) => {
                if let Some(status) = parse_status(&message) {
                    self.state.report_playback_status(status);
                }
                Ok(self.model_status())
            }
            Err(error) => Err(format!("Playback shutdown request failed: {error}")),
        }
    }

    fn send_playback(&mut self, request_id: u64, command: Command) -> Result<String, String> {
        let response = self.playback.send(Request {
            request_id,
            command,
        })?;
        let message = validate_playback_response(request_id, response)?;
        self.record_playback_details(&message);
        Ok(message)
    }

    /// Caches the detail fields (position/duration/metadata) from a
    /// Playback status message for forwarding to the UI. Unknown or
    /// malformed fields degrade to defaults, never to a failed command.
    fn record_playback_details(&mut self, playback_message: &str) {
        for field in playback_message.split(';') {
            let Some((key, value)) = field.split_once('=') else {
                continue;
            };
            match key {
                "pos" => {
                    self.last_playback_position_seconds =
                        value.parse().unwrap_or(self.last_playback_position_seconds)
                }
                "dur" => {
                    self.last_playback_duration_seconds =
                        value.parse().unwrap_or(self.last_playback_duration_seconds)
                }
                "title" => {
                    self.last_track_title = (!value.is_empty()).then(|| value.to_owned());
                }
                "artist" => {
                    self.last_track_artist = (!value.is_empty()).then(|| value.to_owned());
                }
                "album" => {
                    self.last_track_album = (!value.is_empty()).then(|| value.to_owned());
                }
                _ => {}
            }
        }
        if playback_message.starts_with("state=stopped") {
            self.last_playback_position_seconds = 0;
            self.last_track_title = None;
            self.last_track_artist = None;
            self.last_track_album = None;
        }
    }

    fn model_status(&self) -> String {
        let state = status_name(self.state.playback_status());
        let session = match self.state.shell_status() {
            super::state::ShellStatus::Running => "running",
            super::state::ShellStatus::Aborted => "aborted",
        };
        let ui = match self.state.ui_lease_status() {
            super::state::UiLeaseStatus::Starting => "starting",
            super::state::UiLeaseStatus::Connected => "connected",
            super::state::UiLeaseStatus::Lost => "lost",
        };
        // Field order is a wire contract with the UI parser:
        // `track=` stays LAST because paths may contain ';'.
        let mut message = format!(
            "state={state};session={session};ui={ui};pos={position};dur={duration}",
            position = self.last_playback_position_seconds,
            duration = self.last_playback_duration_seconds,
        );
        if let Some(title) = &self.last_track_title {
            message.push_str(";title=");
            message.push_str(title);
        }
        if let Some(artist) = &self.last_track_artist {
            message.push_str(";artist=");
            message.push_str(artist);
        }
        if let Some(album) = &self.last_track_album {
            message.push_str(";album=");
            message.push_str(album);
        }
        if let Some(track) = self.state.selected_track() {
            message.push_str(";track=");
            message.push_str(track);
        }
        message
    }
}

fn validate_playback_response(request_id: u64, response: Response) -> Result<String, String> {
    if response.request_id != request_id {
        return Err(format!(
            "Playback response id {} does not match request id {request_id}",
            response.request_id
        ));
    }
    response.result
}

fn parse_status(message: &str) -> Option<PlaybackStatus> {
    let value = message.strip_prefix("state=")?.split(';').next()?;
    match value {
        "playing" => Some(PlaybackStatus::Playing),
        "paused" => Some(PlaybackStatus::Paused),
        "stopped" => Some(PlaybackStatus::Stopped),
        _ => None,
    }
}

fn status_name(status: PlaybackStatus) -> &'static str {
    match status {
        PlaybackStatus::Playing => "playing",
        PlaybackStatus::Paused => "paused",
        PlaybackStatus::Stopped => "stopped",
    }
}

/// Runs the long-lived Model process; redb and last-track writes stay here.
pub fn run_service(
    service_name: &str,
    playback_service_name: &str,
    database_path: &Path,
) -> ModelResult<()> {
    let node = create_node()?;
    let name = service_name.try_into()?;
    let service = node
        .service_builder(&name)
        .request_response::<[u8], [u8]>()
        .max_servers(1)
        .open_or_create()?;
    let server = service
        .server_builder()
        .initial_max_slice_len(MAX_FRAME_BYTES)
        .create()?;

    let store = SessionStore::open(database_path)?;
    let playback = IpcPlaybackClient::new(playback_service_name);
    let mut model = ModelController::new(store, playback)?;

    println!("READY");
    std::io::stdout().flush()?;
    loop {
        model.tick_at(Instant::now());
        if let Some(active_request) = server.receive()? {
            let request = Request::decode(active_request.payload())?;
            let response = model.handle_request(request);
            let frame = response.encode()?;
            let response = active_request
                .loan_slice_uninit(frame.len())?
                .write_from_fn(|index| frame[index]);
            response.send()?;
            if !model.is_running() {
                break;
            }
        } else {
            thread::sleep(POLL_INTERVAL);
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{ModelController, PlaybackClient};
    use crate::{
        alpha::{
            protocol::{Command, Request, Response},
            state::{PlaybackIntent, PlaybackStatus},
            store::SessionStore,
        },
        testing::TempDirectory,
    };

    #[derive(Default)]
    struct FakePlayback {
        status: PlaybackStatus,
        calls: usize,
        commands: Vec<Command>,
        stop_failures_remaining: usize,
    }

    impl PlaybackClient for FakePlayback {
        fn send(&mut self, request: Request) -> Result<Response, String> {
            self.calls += 1;
            self.commands.push(request.command.clone());
            let result = match request.command {
                Command::Status => Ok(fake_status(self.status)),
                Command::Play { .. } => {
                    self.status = PlaybackStatus::Playing;
                    Ok(fake_status(self.status))
                }
                Command::LoadPaused { .. } => {
                    self.status = PlaybackStatus::Paused;
                    Ok(fake_status(self.status))
                }
                Command::Pause => {
                    self.status = PlaybackStatus::Paused;
                    Ok(fake_status(self.status))
                }
                Command::Resume => {
                    self.status = PlaybackStatus::Playing;
                    Ok(fake_status(self.status))
                }
                Command::Stop if self.stop_failures_remaining > 0 => {
                    self.stop_failures_remaining -= 1;
                    Err("temporary stop failure".to_owned())
                }
                Command::Stop | Command::Shutdown => {
                    self.status = PlaybackStatus::Stopped;
                    Ok(fake_status(self.status))
                }
                Command::Search { .. } | Command::UiHeartbeat | Command::ShellAborted => {
                    Err("unsupported command".to_owned())
                }
            };
            Ok(match result {
                Ok(message) => Response::success(request.request_id, message),
                Err(message) => Response::error(request.request_id, message),
            })
        }
    }

    fn fake_status(status: PlaybackStatus) -> String {
        let value = match status {
            PlaybackStatus::Stopped => "stopped",
            PlaybackStatus::Paused => "paused",
            PlaybackStatus::Playing => "playing",
        };
        format!("state={value}")
    }

    fn controller(temp_dir: &TempDirectory) -> ModelController<FakePlayback> {
        let store = SessionStore::open(&temp_dir.path().join("session.redb")).unwrap();
        ModelController::new(store, FakePlayback::default()).unwrap()
    }

    #[test]
    fn persisted_track_is_loaded_by_playback_paused_on_model_startup() {
        let temp_dir = TempDirectory::new();
        let path = r"C:\Music\Björk\last.flac";
        let store = SessionStore::open(&temp_dir.path().join("session.redb")).unwrap();
        store.save_last_track(path).unwrap();

        let playback = FakePlayback::default();
        let model = ModelController::new(store, playback).unwrap();

        assert_eq!(model.state().selected_track(), Some(path));
        assert_eq!(model.state().playback_status(), PlaybackStatus::Paused);
        assert_eq!(
            model.playback.commands,
            [Command::LoadPaused {
                path: path.to_owned()
            }]
        );
    }

    #[test]
    fn startup_grace_allows_wezterm_to_launch_before_ui_lease_is_required() {
        let temp_dir = TempDirectory::new();
        let store = SessionStore::open(&temp_dir.path().join("session.redb")).unwrap();
        let playback = FakePlayback {
            status: PlaybackStatus::Playing,
            ..FakePlayback::default()
        };
        let mut model = ModelController::new(store, playback).unwrap();
        model.handle_request(Request {
            request_id: 1,
            command: Command::Status,
        });
        let startup = model.started_at;

        model.tick_at(startup + super::UI_LEASE_TIMEOUT);
        assert_eq!(
            model.state().ui_lease_status(),
            super::super::state::UiLeaseStatus::Starting
        );
        assert!(!model.playback.commands.contains(&Command::Stop));

        model.tick_at(startup + super::UI_STARTUP_GRACE);
        assert_eq!(
            model.state().ui_lease_status(),
            super::super::state::UiLeaseStatus::Lost
        );
        assert!(model.playback.commands.contains(&Command::Stop));
    }

    #[test]
    fn ui_lease_expiry_stops_playback_and_reconnection_does_not_resume_it() {
        let temp_dir = TempDirectory::new();
        let store = SessionStore::open(&temp_dir.path().join("session.redb")).unwrap();
        let playback = FakePlayback {
            status: PlaybackStatus::Playing,
            stop_failures_remaining: 1,
            ..FakePlayback::default()
        };
        let mut model = ModelController::new(store, playback).unwrap();
        model.handle_request(Request {
            request_id: 1,
            command: Command::UiHeartbeat,
        });
        let lease_started = model.last_ui_heartbeat.unwrap();

        model.tick_at(lease_started + super::UI_LEASE_TIMEOUT);

        assert_eq!(model.state().playback_status(), PlaybackStatus::Playing);
        assert_eq!(
            model.state().ui_lease_status(),
            super::super::state::UiLeaseStatus::Lost
        );
        model.tick_at(lease_started + super::UI_LEASE_TIMEOUT + super::STOP_RETRY_INTERVAL);
        assert_eq!(model.state().playback_status(), PlaybackStatus::Stopped);
        assert_eq!(
            model
                .playback
                .commands
                .iter()
                .filter(|command| **command == Command::Stop)
                .count(),
            2
        );

        let response = model.handle_request(Request {
            request_id: 2,
            command: Command::UiHeartbeat,
        });
        assert!(response.result.unwrap().contains("ui=connected"));
        assert_eq!(model.state().playback_status(), PlaybackStatus::Stopped);
        assert!(!model.playback.commands.contains(&Command::Resume));
    }

    #[test]
    fn shell_abort_stops_playback_but_keeps_model_available_for_status() {
        let temp_dir = TempDirectory::new();
        let store = SessionStore::open(&temp_dir.path().join("session.redb")).unwrap();
        let playback = FakePlayback {
            status: PlaybackStatus::Playing,
            ..FakePlayback::default()
        };
        let mut model = ModelController::new(store, playback).unwrap();

        model.handle_request(Request {
            request_id: 1,
            command: Command::Status,
        });
        let aborted = model.handle_request(Request {
            request_id: 2,
            command: Command::ShellAborted,
        });

        assert!(aborted.result.unwrap().contains("session=aborted"));
        assert_eq!(model.state().playback_status(), PlaybackStatus::Stopped);
        assert!(model.is_running());

        let status = model.handle_request(Request {
            request_id: 3,
            command: Command::UiHeartbeat,
        });
        assert!(status.result.unwrap().contains("session=aborted"));
    }

    #[test]
    fn missing_track_does_not_send_play_or_claim_playing() {
        let temp_dir = TempDirectory::new();
        let mut model = controller(&temp_dir);
        let response = model.handle_request(Request {
            request_id: 1,
            command: Command::Play {
                path: temp_dir
                    .path()
                    .join("missing.wav")
                    .to_string_lossy()
                    .into_owned(),
            },
        });

        assert!(response.result.is_err());
        assert_eq!(model.state().playback_status(), PlaybackStatus::Stopped);
        assert_eq!(model.state().playback_intent(), PlaybackIntent::Stop);
    }

    #[test]
    fn playback_status_is_reported_from_the_playback_client() {
        let temp_dir = TempDirectory::new();
        let store = SessionStore::open(&temp_dir.path().join("session.redb")).unwrap();
        let playback = FakePlayback {
            status: PlaybackStatus::Paused,
            ..FakePlayback::default()
        };
        let mut model = ModelController::new(store, playback).unwrap();

        let response = model.handle_request(Request {
            request_id: 7,
            command: Command::Status,
        });

        assert_eq!(
            response.result,
            Ok("state=paused;session=running;ui=starting;pos=0;dur=0".to_owned())
        );
        assert_eq!(model.state().playback_status(), PlaybackStatus::Paused);
    }

    #[test]
    fn shutdown_requests_playback_stop_and_marks_session_aborted() {
        let temp_dir = TempDirectory::new();
        let mut model = controller(&temp_dir);

        let response = model.handle_request(Request {
            request_id: 9,
            command: Command::Shutdown,
        });

        assert_eq!(
            response.result,
            Ok("state=stopped;session=aborted;ui=starting;pos=0;dur=0".to_owned())
        );
        assert!(!model.is_running());
        assert_eq!(model.state().playback_intent(), PlaybackIntent::Stop);
    }
}
