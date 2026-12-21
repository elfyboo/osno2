//! Shell-facing CLI controller: one invocation, one Model request.
//!
//! The `MusicCommand` enum is the parsed form of
//! `osno2 play <path> | pause | resume | stop | status`; clap owns all
//! usage validation. `run` sends the single correlated request to the
//! Model service, prints the result, and exits. It never opens the
//! database or touches the audio device directly.

use std::{error::Error, io, time::Duration};

use clap::Subcommand;

use super::{
    ipc::{next_request_id, request_command},
    model::MODEL_SERVICE_NAME,
    protocol::{Command, Request},
};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

/// Music commands accepted from the user's shell.
#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum MusicCommand {
    /// Play a local audio file, e.g. `osno2 play "D:\Audio\track.flac"`.
    Play {
        /// Path to the local audio file to play.
        path: String,
    },
    /// Pause the current track.
    Pause,
    /// Resume the paused track.
    Resume,
    /// Stop playback.
    Stop,
    /// Print the current playback/session status.
    Status,
}

/// Sends a parsed music command to the Model service and prints the result.
pub fn run(music_command: MusicCommand) -> Result<(), Box<dyn Error>> {
    let command = match music_command {
        MusicCommand::Play { path } => Command::Play { path },
        MusicCommand::Pause => Command::Pause,
        MusicCommand::Resume => Command::Resume,
        MusicCommand::Stop => Command::Stop,
        MusicCommand::Status => Command::Status,
    };

    let response = request_command(
        MODEL_SERVICE_NAME,
        Request {
            request_id: next_request_id(),
            command,
        },
        REQUEST_TIMEOUT,
    )?;

    match response.result {
        Ok(message) => {
            println!("{message}");
            Ok(())
        }
        Err(message) => Err(Box::new(io::Error::other(message))),
    }
}
