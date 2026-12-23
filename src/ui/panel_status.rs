//! The status snapshot the UI renders, parsed from the Model's reply.
//!
//! Wire format (Model → UI heartbeat response):
//! `state=…;session=…;ui=…;pos=…;dur=…;title=…;artist=…;album=…;track=…`
//! with `track=` always last because paths may themselves contain `;`.
//! The pre-metadata format (`state;session;ui;track`) still parses.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelPlaybackState {
    Playing,
    Paused,
    Stopped,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PanelStatus {
    pub playback_state: PanelPlaybackState,
    pub shell_is_running: bool,
    pub ui_is_connected: bool,
    pub position_seconds: u64,
    pub duration_seconds: u64,
    pub track_title: Option<String>,
    pub track_artist: Option<String>,
    pub track_album: Option<String>,
    pub track_path: Option<String>,
}

impl PanelStatus {
    pub fn is_playing(&self) -> bool {
        self.playback_state == PanelPlaybackState::Playing
    }

    /// Title for display: probed track title, else the file name
    /// portion of the path, else nothing.
    pub fn display_title(&self) -> Option<String> {
        if let Some(title) = &self.track_title {
            return Some(title.clone());
        }
        self.track_path
            .as_deref()
            .and_then(|path| path.rsplit(['\\', '/']).next())
            .filter(|file_name| !file_name.is_empty())
            .map(str::to_owned)
    }
}

fn field_value<'a>(field: &'a str, expected_key: &str) -> Option<&'a str> {
    let (key, value) = field.split_once('=')?;
    (key == expected_key).then_some(value)
}

fn nonempty_field(fields: &[&str], index: usize, expected_key: &str) -> Option<String> {
    let value = field_value(fields.get(index)?, expected_key)?;
    (!value.is_empty()).then(|| value.to_owned())
}

/// Parses one Model status snapshot. Returns `None` for incomplete or
/// malformed snapshots — the UI shows its unavailable state instead.
pub fn parse_status(message: &str) -> Option<PanelStatus> {
    let fields: Vec<&str> = message.split(';').collect();
    if fields.len() < 3 {
        return None;
    }
    let playback_state = match field_value(fields[0], "state")? {
        "playing" => PanelPlaybackState::Playing,
        "paused" => PanelPlaybackState::Paused,
        "stopped" => PanelPlaybackState::Stopped,
        _ => return None,
    };
    let shell_is_running = match field_value(fields[1], "session")? {
        "running" => true,
        "aborted" => false,
        _ => return None,
    };
    let ui_is_connected = match field_value(fields[2], "ui")? {
        "connected" => true,
        "starting" | "lost" => false,
        _ => return None,
    };

    let mut status = PanelStatus {
        playback_state,
        shell_is_running,
        ui_is_connected,
        position_seconds: 0,
        duration_seconds: 0,
        track_title: None,
        track_artist: None,
        track_album: None,
        track_path: None,
    };

    for (index, field) in fields.iter().enumerate().skip(3) {
        if let Some(track_path) = field.strip_prefix("track=") {
            // Everything after `track=` — including any further ';' —
            // belongs to the path.
            let remaining = fields[index + 1..].join(";");
            status.track_path = Some(if remaining.is_empty() {
                track_path.to_owned()
            } else {
                format!("{track_path};{remaining}")
            });
            break;
        } else if let Some(position) = field.strip_prefix("pos=") {
            status.position_seconds = position.parse().unwrap_or(0);
        } else if let Some(duration) = field.strip_prefix("dur=") {
            status.duration_seconds = duration.parse().unwrap_or(0);
        } else if field.starts_with("title=") {
            status.track_title = nonempty_field(&fields, index, "title");
        } else if field.starts_with("artist=") {
            status.track_artist = nonempty_field(&fields, index, "artist");
        } else if field.starts_with("album=") {
            status.track_album = nonempty_field(&fields, index, "album");
        }
    }

    Some(status)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_full_snapshot_with_semicolons_in_track_path() {
        let status = parse_status(
            "state=playing;session=running;ui=connected;pos=42;dur=187;\
             title=Live Set;artist=The Band;album=Bootleg;track=C:\\Music\\live;set\\song.flac",
        )
        .expect("full snapshot parses");

        assert_eq!(status.playback_state, PanelPlaybackState::Playing);
        assert!(status.shell_is_running);
        assert!(status.ui_is_connected);
        assert_eq!(status.position_seconds, 42);
        assert_eq!(status.duration_seconds, 187);
        assert_eq!(status.track_title.as_deref(), Some("Live Set"));
        assert_eq!(status.track_artist.as_deref(), Some("The Band"));
        assert_eq!(status.track_album.as_deref(), Some("Bootleg"));
        assert_eq!(
            status.track_path.as_deref(),
            Some(r"C:\Music\live;set\song.flac")
        );
    }

    #[test]
    fn parses_legacy_snapshot_without_detail_fields() {
        let status =
            parse_status("state=paused;session=running;ui=connected;track=C:\\Music\\song.flac")
                .expect("legacy snapshot parses");

        assert_eq!(status.playback_state, PanelPlaybackState::Paused);
        assert_eq!(status.position_seconds, 0);
        assert_eq!(status.duration_seconds, 0);
        assert_eq!(status.track_path.as_deref(), Some(r"C:\Music\song.flac"));
        assert_eq!(status.display_title().as_deref(), Some("song.flac"));
    }

    #[test]
    fn empty_metadata_fields_become_none() {
        let status = parse_status(
            "state=playing;session=running;ui=connected;pos=1;dur=2;title=;artist=;album=;track=x.wav",
        )
        .expect("snapshot with empty fields parses");

        assert_eq!(status.track_title, None);
        assert_eq!(status.track_artist, None);
        assert_eq!(status.track_album, None);
        assert_eq!(status.display_title().as_deref(), Some("x.wav"));
    }

    #[test]
    fn incomplete_snapshots_are_rejected() {
        assert_eq!(parse_status("state=playing"), None);
        assert_eq!(
            parse_status("state=bogus;session=running;ui=connected"),
            None
        );
        assert_eq!(parse_status(""), None);
    }
}
