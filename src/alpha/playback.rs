//! Playback service: owns the decoder and the audio output device.
//!
//! Accepts playback commands from the Model only, drives an `AudioSink`,
//! and reports the sink's actual state back. It opens no database and
//! writes no metadata. The sink is behind a trait so controllers are
//! testable with a fake sink and no audio hardware.

use std::{error::Error, io::Write, path::Path, thread, time::Duration};

use super::{
    decoder::TrackMetadata,
    output::{AudioOutput, OutputError},
    protocol::{Command, MAX_FRAME_BYTES, Request, Response},
    runtime::create_node,
    state::PlaybackStatus,
};

const POLL_INTERVAL: Duration = Duration::from_millis(5);

type PlaybackResult<T> = Result<T, Box<dyn Error>>;

pub trait AudioSink {
    fn start(&mut self, path: &Path) -> Result<(), String>;
    fn load_paused(&mut self, path: &Path) -> Result<(), String>;
    fn pause(&mut self) -> Result<(), String>;
    fn resume(&mut self) -> Result<(), String>;
    fn stop(&mut self);
    fn status(&self) -> PlaybackStatus;
    /// Playback position in whole seconds. Defaults to 0 for sinks
    /// that cannot report it (test fakes).
    fn position_seconds(&self) -> u64 {
        0
    }
    /// Total track duration in whole seconds, 0 when unknown.
    fn duration_seconds(&self) -> u64 {
        0
    }
    /// Display metadata for the loaded track, default when unknown.
    fn metadata(&self) -> TrackMetadata {
        TrackMetadata::default()
    }
}

#[derive(Default)]
pub struct CpalAudioSink {
    output: Option<AudioOutput>,
}

impl AudioSink for CpalAudioSink {
    fn start(&mut self, path: &Path) -> Result<(), String> {
        if self.output.is_none() {
            self.output = Some(AudioOutput::new().map_err(output_error_message)?);
        }
        self.output
            .as_mut()
            .expect("output was initialized")
            .start(path)
            .map_err(output_error_message)
    }

    fn load_paused(&mut self, path: &Path) -> Result<(), String> {
        if self.output.is_none() {
            self.output = Some(AudioOutput::new().map_err(output_error_message)?);
        }
        self.output
            .as_mut()
            .expect("output was initialized")
            .start_paused(path)
            .map_err(output_error_message)
    }

    fn pause(&mut self) -> Result<(), String> {
        let output = self
            .output
            .as_ref()
            .ok_or_else(|| "no track is loaded".to_owned())?;
        if output.status() != PlaybackStatus::Playing {
            return Err("playback is not currently playing".to_owned());
        }
        output.pause();
        Ok(())
    }

    fn resume(&mut self) -> Result<(), String> {
        let output = self
            .output
            .as_ref()
            .ok_or_else(|| "no track is loaded".to_owned())?;
        if output.status() != PlaybackStatus::Paused {
            return Err("playback is not currently paused".to_owned());
        }
        output.resume();
        Ok(())
    }

    fn stop(&mut self) {
        if let Some(output) = &mut self.output {
            output.stop();
        }
    }

    fn status(&self) -> PlaybackStatus {
        self.output
            .as_ref()
            .map_or(PlaybackStatus::Stopped, AudioOutput::status)
    }

    fn position_seconds(&self) -> u64 {
        self.output
            .as_ref()
            .map_or(0, AudioOutput::position_seconds)
    }

    fn duration_seconds(&self) -> u64 {
        self.output
            .as_ref()
            .map_or(0, AudioOutput::duration_seconds)
    }

    fn metadata(&self) -> TrackMetadata {
        self.output
            .as_ref()
            .and_then(|output| output.metadata().cloned())
            .unwrap_or_default()
    }
}

/// Display-only metadata must not break the `key=value;key=value`
/// status framing, so its separators are flattened to spaces.
fn sanitize_status_field(value: &str) -> String {
    value.replace([';', '='], " ")
}

fn output_error_message(error: OutputError) -> String {
    error.to_string()
}

pub struct PlaybackController<S: AudioSink> {
    sink: S,
    current_track: Option<String>,
    running: bool,
}

impl<S: AudioSink> PlaybackController<S> {
    pub fn new(sink: S) -> Self {
        Self {
            sink,
            current_track: None,
            running: true,
        }
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    pub fn handle_request(&mut self, request: Request) -> Response {
        let request_id = request.request_id;
        let result = match request.command {
            Command::Play { path } => match self.sink.start(Path::new(&path)) {
                Ok(()) => {
                    self.current_track = Some(path);
                    Ok(self.status_message())
                }
                Err(error) => Err(error),
            },
            Command::LoadPaused { path } => match self.sink.load_paused(Path::new(&path)) {
                Ok(()) => {
                    self.current_track = Some(path);
                    Ok(self.status_message())
                }
                Err(error) => Err(error),
            },
            Command::Pause => self.sink.pause().map(|()| self.status_message()),
            Command::Resume => self.sink.resume().map(|()| self.status_message()),
            Command::Stop => {
                self.sink.stop();
                self.current_track = None;
                Ok(self.status_message())
            }
            Command::Status => Ok(self.status_message()),
            Command::Shutdown => {
                self.sink.stop();
                self.current_track = None;
                self.running = false;
                Ok("state=stopped".to_owned())
            }
            Command::Search { .. } | Command::UiHeartbeat | Command::ShellAborted => {
                Err("command is not supported by the Playback service".to_owned())
            }
        };

        match result {
            Ok(message) => Response::success(request_id, message),
            Err(message) => Response::error(request_id, message),
        }
    }

    fn status_message(&self) -> String {
        let status = match self.sink.status() {
            PlaybackStatus::Stopped => "stopped",
            PlaybackStatus::Paused => "paused",
            PlaybackStatus::Playing => "playing",
        };
        match &self.current_track {
            // Field order is a wire contract with the Model/UI parsers:
            // `track=` stays LAST because paths may contain ';'.
            // Metadata values are sanitized to the same alphabet.
            Some(track) => {
                let metadata = self.sink.metadata();
                format!(
                    "state={status};pos={position};dur={duration};title={title};artist={artist};album={album};track={track}",
                    position = self.sink.position_seconds(),
                    duration = self.sink.duration_seconds(),
                    title = sanitize_status_field(metadata.title.as_deref().unwrap_or_default()),
                    artist = sanitize_status_field(metadata.artist.as_deref().unwrap_or_default()),
                    album = sanitize_status_field(metadata.album.as_deref().unwrap_or_default()),
                )
            }
            None => format!("state={status}"),
        }
    }
}

/// Runs the long-lived Playback process. The Model is the intended client.
pub fn run_service(service_name: &str) -> PlaybackResult<()> {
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
    let mut controller = PlaybackController::new(CpalAudioSink::default());

    println!("READY");
    std::io::stdout().flush()?;
    loop {
        if let Some(active_request) = server.receive()? {
            let request = Request::decode(active_request.payload())?;
            let response = controller.handle_request(request);
            let frame = response.encode()?;
            let response = active_request
                .loan_slice_uninit(frame.len())?
                .write_from_fn(|index| frame[index]);
            response.send()?;
            if !controller.is_running() {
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
    use std::path::Path;

    use super::{AudioSink, PlaybackController};
    use crate::alpha::{
        protocol::{Command, Request},
        state::PlaybackStatus,
    };

    #[derive(Default)]
    struct FakeSink {
        status: PlaybackStatus,
    }

    impl AudioSink for FakeSink {
        fn start(&mut self, path: &Path) -> Result<(), String> {
            if path.ends_with("missing.wav") {
                return Err("input file was not found".to_owned());
            }
            self.status = PlaybackStatus::Playing;
            Ok(())
        }

        fn load_paused(&mut self, path: &Path) -> Result<(), String> {
            if path.ends_with("missing.wav") {
                return Err("input file was not found".to_owned());
            }
            self.status = PlaybackStatus::Paused;
            Ok(())
        }

        fn pause(&mut self) -> Result<(), String> {
            if self.status != PlaybackStatus::Playing {
                return Err("playback is not currently playing".to_owned());
            }
            self.status = PlaybackStatus::Paused;
            Ok(())
        }

        fn resume(&mut self) -> Result<(), String> {
            if self.status != PlaybackStatus::Paused {
                return Err("playback is not currently paused".to_owned());
            }
            self.status = PlaybackStatus::Playing;
            Ok(())
        }

        fn stop(&mut self) {
            self.status = PlaybackStatus::Stopped;
        }

        fn status(&self) -> PlaybackStatus {
            self.status
        }
    }

    fn request(id: u64, command: Command) -> Request {
        Request {
            request_id: id,
            command,
        }
    }

    #[test]
    fn fake_sink_drives_play_pause_resume_and_stop() {
        let mut controller = PlaybackController::new(FakeSink::default());

        assert_eq!(
            controller
                .handle_request(request(
                    1,
                    Command::Play {
                        path: "song.wav".to_owned(),
                    },
                ))
                .result,
            Ok("state=playing;pos=0;dur=0;title=;artist=;album=;track=song.wav".to_owned())
        );
        assert_eq!(
            controller.handle_request(request(2, Command::Pause)).result,
            Ok("state=paused;pos=0;dur=0;title=;artist=;album=;track=song.wav".to_owned())
        );
        assert_eq!(
            controller
                .handle_request(request(3, Command::Resume))
                .result,
            Ok("state=playing;pos=0;dur=0;title=;artist=;album=;track=song.wav".to_owned())
        );
        assert_eq!(
            controller.handle_request(request(4, Command::Stop)).result,
            Ok("state=stopped".to_owned())
        );
    }

    #[test]
    fn restore_loads_track_paused_without_starting_playback() {
        let mut controller = PlaybackController::new(FakeSink::default());
        let response = controller.handle_request(request(
            1,
            Command::LoadPaused {
                path: "restored.wav".to_owned(),
            },
        ));

        assert_eq!(
            response.result,
            Ok("state=paused;pos=0;dur=0;title=;artist=;album=;track=restored.wav".to_owned())
        );
    }

    #[test]
    fn failed_play_does_not_claim_playing_or_replace_selection() {
        let mut controller = PlaybackController::new(FakeSink::default());
        let response = controller.handle_request(request(
            1,
            Command::Play {
                path: "missing.wav".to_owned(),
            },
        ));

        assert_eq!(response.result, Err("input file was not found".to_owned()));
        assert_eq!(
            controller
                .handle_request(request(2, Command::Status))
                .result,
            Ok("state=stopped".to_owned())
        );
    }

    #[test]
    fn shutdown_stops_sink_and_exits_service_loop() {
        let mut controller = PlaybackController::new(FakeSink::default());
        controller.handle_request(request(
            1,
            Command::Play {
                path: "song.wav".to_owned(),
            },
        ));

        let response = controller.handle_request(request(2, Command::Shutdown));

        assert_eq!(response.result, Ok("state=stopped".to_owned()));
        assert!(!controller.is_running());
    }
}
