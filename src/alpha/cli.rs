use std::{
    error::Error,
    io,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use super::{
    ipc::request_command,
    model::MODEL_SERVICE_NAME,
    protocol::{Command, Request},
};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

pub fn dispatch(args: &[String]) -> Result<(), Box<dyn Error>> {
    let Some((verb, parameters)) = args.split_first() else {
        return Err(invalid_usage("expected a music command"));
    };

    let command = match verb.as_str() {
        "play" if parameters.len() == 1 => Command::Play {
            path: parameters[0].clone(),
        },
        "play" => return Err(invalid_usage("usage: osno2 play <local-file-path>")),
        "pause" if parameters.is_empty() => Command::Pause,
        "resume" if parameters.is_empty() => Command::Resume,
        "stop" if parameters.is_empty() => Command::Stop,
        "status" if parameters.is_empty() => Command::Status,
        "pause" | "resume" | "stop" | "status" => {
            return Err(invalid_usage(&format!("usage: osno2 {verb}")));
        }
        _ => {
            return Err(invalid_usage(
                "commands: play <path>, pause, resume, stop, status",
            ));
        }
    };

    let request_id = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as u64;
    let response = request_command(
        MODEL_SERVICE_NAME,
        Request {
            request_id,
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

fn invalid_usage(message: &str) -> Box<dyn Error> {
    Box::new(io::Error::new(
        io::ErrorKind::InvalidInput,
        message.to_owned(),
    ))
}
