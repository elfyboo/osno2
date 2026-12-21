//! Wire protocol for alpha IPC: bounded, versioned byte frames.
//!
//! Frame layout: magic, version, tag, request ID (u64 LE), payload
//! length (u32 LE), payload. Decoding is fail-closed — oversized,
//! truncated, wrong-version, or unknown-tag frames are explicit errors,
//! never silently truncated or partially applied.

use thiserror::Error;

const MAGIC: [u8; 4] = *b"OSN2";
pub const PROTOCOL_VERSION: u8 = 1;
pub const MAX_PAYLOAD_BYTES: usize = 32 * 1024;
const HEADER_LEN: usize = 18;
pub const MAX_FRAME_BYTES: usize = HEADER_LEN + MAX_PAYLOAD_BYTES;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub request_id: u64,
    pub command: Command,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Play {
        path: String,
    },
    /// Loads a selection without starting output. Used only for paused startup restore.
    LoadPaused {
        path: String,
    },
    Search {
        query: String,
    },
    Pause,
    Resume,
    Stop,
    Status,
    Shutdown,
    /// UI liveness and shell lifecycle notifications sent to the Model.
    UiHeartbeat,
    ShellAborted,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Response {
    pub request_id: u64,
    pub result: Result<String, String>,
}

impl Response {
    pub fn success(request_id: u64, message: impl Into<String>) -> Self {
        Self {
            request_id,
            result: Ok(message.into()),
        }
    }

    pub fn error(request_id: u64, message: impl Into<String>) -> Self {
        Self {
            request_id,
            result: Err(message.into()),
        }
    }

    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        let (tag, message) = match &self.result {
            Ok(message) => (0x80, message),
            Err(message) => (0x81, message),
        };
        encode_frame(tag, self.request_id, message.as_bytes())
    }

    pub fn decode(frame: &[u8]) -> Result<Self, ProtocolError> {
        let (tag, request_id, payload) = decode_frame(frame)?;
        let message = decode_text(payload)?;
        let result = match tag {
            0x80 => Ok(message),
            0x81 => Err(message),
            _ => return Err(ProtocolError::UnknownResponseTag(tag)),
        };

        Ok(Self { request_id, result })
    }
}

#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum ProtocolError {
    #[error("protocol frame is shorter than its {HEADER_LEN}-byte header")]
    TruncatedHeader,
    #[error("protocol frame has an invalid magic value")]
    InvalidMagic,
    #[error("unsupported protocol version {0}")]
    UnsupportedVersion(u8),
    #[error("unknown command tag {0}")]
    UnknownCommand(u8),
    #[error("unknown response tag {0:#x}")]
    UnknownResponseTag(u8),
    #[error("payload is {actual} bytes; maximum is {max} bytes")]
    PayloadTooLarge { actual: usize, max: usize },
    #[error("frame declares {declared} payload bytes but contains {actual}")]
    PayloadLengthMismatch { declared: usize, actual: usize },
    #[error("command tag {tag} does not accept a payload")]
    UnexpectedPayload { tag: u8 },
    #[error("command payload is not valid UTF-8")]
    InvalidUtf8,
}

impl Request {
    /// Encodes a request as a bounded, versioned byte frame suitable for IPC.
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        let (tag, payload): (u8, &[u8]) = match &self.command {
            Command::Play { path } => (1, path.as_bytes()),
            Command::Search { query } => (2, query.as_bytes()),
            Command::Pause => (3, &[]),
            Command::Resume => (4, &[]),
            Command::Stop => (5, &[]),
            Command::Status => (6, &[]),
            Command::Shutdown => (7, &[]),
            Command::LoadPaused { path } => (8, path.as_bytes()),
            Command::UiHeartbeat => (9, &[]),
            Command::ShellAborted => (10, &[]),
        };
        encode_frame(tag, self.request_id, payload)
    }

    /// Decodes a complete frame. Extra bytes and truncated payloads are rejected.
    pub fn decode(frame: &[u8]) -> Result<Self, ProtocolError> {
        let (tag, request_id, payload) = decode_frame(frame)?;
        let command = match tag {
            1 => Command::Play {
                path: decode_text(payload)?,
            },
            2 => Command::Search {
                query: decode_text(payload)?,
            },
            8 => Command::LoadPaused {
                path: decode_text(payload)?,
            },
            3..=7 | 9..=10 if payload.is_empty() => match tag {
                3 => Command::Pause,
                4 => Command::Resume,
                5 => Command::Stop,
                6 => Command::Status,
                7 => Command::Shutdown,
                9 => Command::UiHeartbeat,
                10 => Command::ShellAborted,
                _ => unreachable!("tag was range checked"),
            },
            3..=7 | 9..=10 => return Err(ProtocolError::UnexpectedPayload { tag }),
            _ => return Err(ProtocolError::UnknownCommand(tag)),
        };

        Ok(Self {
            request_id,
            command,
        })
    }
}

fn encode_frame(tag: u8, request_id: u64, payload: &[u8]) -> Result<Vec<u8>, ProtocolError> {
    if payload.len() > MAX_PAYLOAD_BYTES {
        return Err(ProtocolError::PayloadTooLarge {
            actual: payload.len(),
            max: MAX_PAYLOAD_BYTES,
        });
    }

    let payload_len = u32::try_from(payload.len()).map_err(|_| ProtocolError::PayloadTooLarge {
        actual: payload.len(),
        max: MAX_PAYLOAD_BYTES,
    })?;

    let mut frame = Vec::with_capacity(HEADER_LEN + payload.len());
    frame.extend_from_slice(&MAGIC);
    frame.push(PROTOCOL_VERSION);
    frame.push(tag);
    frame.extend_from_slice(&request_id.to_le_bytes());
    frame.extend_from_slice(&payload_len.to_le_bytes());
    frame.extend_from_slice(payload);
    Ok(frame)
}

fn decode_frame(frame: &[u8]) -> Result<(u8, u64, &[u8]), ProtocolError> {
    if frame.len() < HEADER_LEN {
        return Err(ProtocolError::TruncatedHeader);
    }
    if frame[..4] != MAGIC {
        return Err(ProtocolError::InvalidMagic);
    }

    let version = frame[4];
    if version != PROTOCOL_VERSION {
        return Err(ProtocolError::UnsupportedVersion(version));
    }

    let tag = frame[5];
    let request_id = u64::from_le_bytes(frame[6..14].try_into().expect("fixed-width slice"));
    let declared_len =
        u32::from_le_bytes(frame[14..18].try_into().expect("fixed-width slice")) as usize;

    if declared_len > MAX_PAYLOAD_BYTES {
        return Err(ProtocolError::PayloadTooLarge {
            actual: declared_len,
            max: MAX_PAYLOAD_BYTES,
        });
    }

    let actual_len = frame.len() - HEADER_LEN;
    if actual_len != declared_len {
        return Err(ProtocolError::PayloadLengthMismatch {
            declared: declared_len,
            actual: actual_len,
        });
    }

    Ok((tag, request_id, &frame[HEADER_LEN..]))
}

fn decode_text(payload: &[u8]) -> Result<String, ProtocolError> {
    std::str::from_utf8(payload)
        .map(str::to_owned)
        .map_err(|_| ProtocolError::InvalidUtf8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_and_query_round_trip_without_changing_spaces_or_unicode() {
        let requests = [
            Request {
                request_id: 42,
                command: Command::Play {
                    path: r"C:\Users\Zoë\Music\夜の 歌.flac".to_owned(),
                },
            },
            Request {
                request_id: 43,
                command: Command::Search {
                    query: "Björk - Joga 🌙".to_owned(),
                },
            },
            Request {
                request_id: 44,
                command: Command::LoadPaused {
                    path: r"C:\Music\restore me.flac".to_owned(),
                },
            },
            Request {
                request_id: 45,
                command: Command::UiHeartbeat,
            },
            Request {
                request_id: 46,
                command: Command::ShellAborted,
            },
            Request {
                request_id: 47,
                command: Command::Shutdown,
            },
        ];

        for request in requests {
            let decoded = Request::decode(&request.encode().unwrap()).unwrap();
            assert_eq!(decoded, request);
        }
    }

    #[test]
    fn response_round_trip_preserves_correlation_and_result() {
        let response = Response::success(0x1234, "Model prêt 🎵");
        let decoded = Response::decode(&response.encode().unwrap()).unwrap();
        assert_eq!(decoded, response);

        let error = Response::error(0x1235, "not available");
        assert_eq!(Response::decode(&error.encode().unwrap()).unwrap(), error);
    }

    #[test]
    fn oversized_text_is_rejected_instead_of_truncated() {
        let request = Request {
            request_id: 1,
            command: Command::Play {
                path: "x".repeat(MAX_PAYLOAD_BYTES + 1),
            },
        };

        assert_eq!(
            request.encode(),
            Err(ProtocolError::PayloadTooLarge {
                actual: MAX_PAYLOAD_BYTES + 1,
                max: MAX_PAYLOAD_BYTES,
            })
        );
    }

    #[test]
    fn decoder_rejects_oversized_declared_payload_before_reading_it() {
        let mut frame = Vec::from(MAGIC);
        frame.push(PROTOCOL_VERSION);
        frame.push(1);
        frame.extend_from_slice(&7_u64.to_le_bytes());
        frame.extend_from_slice(&((MAX_PAYLOAD_BYTES + 1) as u32).to_le_bytes());

        assert_eq!(
            Request::decode(&frame),
            Err(ProtocolError::PayloadTooLarge {
                actual: MAX_PAYLOAD_BYTES + 1,
                max: MAX_PAYLOAD_BYTES,
            })
        );
    }

    #[test]
    fn unknown_version_and_command_fail_closed() {
        let request = Request {
            request_id: 9,
            command: Command::Status,
        };
        let encoded = request.encode().unwrap();

        let mut wrong_version = encoded.clone();
        wrong_version[4] = PROTOCOL_VERSION + 1;
        assert_eq!(
            Request::decode(&wrong_version),
            Err(ProtocolError::UnsupportedVersion(PROTOCOL_VERSION + 1))
        );

        let mut unknown_command = encoded;
        unknown_command[5] = 0xff;
        assert_eq!(
            Request::decode(&unknown_command),
            Err(ProtocolError::UnknownCommand(0xff))
        );
    }

    #[test]
    fn malformed_text_and_unexpected_payload_are_rejected() {
        let mut invalid_utf8 = Request {
            request_id: 1,
            command: Command::Play {
                path: "a".to_owned(),
            },
        }
        .encode()
        .unwrap();
        *invalid_utf8.last_mut().unwrap() = 0xff;
        assert_eq!(
            Request::decode(&invalid_utf8),
            Err(ProtocolError::InvalidUtf8)
        );

        let mut status_with_payload = Request {
            request_id: 2,
            command: Command::Status,
        }
        .encode()
        .unwrap();
        status_with_payload[14..18].copy_from_slice(&1_u32.to_le_bytes());
        status_with_payload.push(b'x');
        assert_eq!(
            Request::decode(&status_with_payload),
            Err(ProtocolError::UnexpectedPayload { tag: 6 })
        );
    }
}
