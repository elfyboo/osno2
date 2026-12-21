//! Passive status pane (top pane of the dedicated WezTerm window).
//!
//! Renders the Model's current snapshot and heartbeats on a poll loop;
//! the heartbeat doubles as the snapshot request and renews the Model's
//! UI lease. It accepts no input and owns no state — if it dies, the
//! Model stops playback while the shell and CLI remain usable.

use std::{error::Error, io, thread, time::Duration};

use ratatui::{
    Terminal,
    backend::CrosstermBackend,
    layout::{Constraint, Layout, Rect},
    style::{Color, Style},
    text::Line,
    widgets::{Block, Borders, Paragraph},
};

use super::{ipc::request_model_command, model::MODEL_SERVICE_NAME, protocol::Command};

const POLL_INTERVAL: Duration = Duration::from_millis(750);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(1);

fn content_areas(area: Rect) -> (Rect, Rect) {
    let content = Block::default().borders(Borders::ALL).inner(area);
    let art_width = content.height.min(content.width);
    let columns =
        Layout::horizontal([Constraint::Length(art_width), Constraint::Min(0)]).split(content);
    (columns[0], columns[1])
}

#[derive(Debug, PartialEq, Eq)]
struct PanelStatus {
    state: String,
    session: String,
    ui: String,
    track: Option<String>,
}

fn parse_status(message: &str) -> Option<PanelStatus> {
    fn value<'a>(field: Option<&'a str>, expected_key: &str) -> Option<&'a str> {
        let (key, value) = field?.split_once('=')?;
        (key == expected_key).then_some(value)
    }

    let mut fields = message.splitn(4, ';');
    let state = value(fields.next(), "state")?.to_owned();
    let session = value(fields.next(), "session")?.to_owned();
    let ui = value(fields.next(), "ui")?.to_owned();
    let track = match fields.next() {
        Some(field) => Some(field.strip_prefix("track=")?.to_owned()),
        None => None,
    };

    Some(PanelStatus {
        state,
        session,
        ui,
        track,
    })
}

/// Runs the passive status pane. Heartbeats are also the current Model snapshot request.
pub fn run_status_panel() -> Result<(), Box<dyn Error>> {
    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::new(backend)?;

    loop {
        let status =
            request_model_command(MODEL_SERVICE_NAME, Command::UiHeartbeat, REQUEST_TIMEOUT)
                .map_err(|error| error.to_string())
                .and_then(|message| {
                    parse_status(&message)
                        .ok_or_else(|| "Model returned an invalid status snapshot".to_owned())
                });

        terminal.draw(|frame| {
            let (title, lines, color) = match &status {
                Ok(status) => {
                    let state_line = format!("Playback: {}", status.state);
                    let session_line = if status.session == "aborted" {
                        "Shell aborted".to_owned()
                    } else {
                        "Shell running".to_owned()
                    };
                    let track_line = status
                        .track
                        .as_deref()
                        .map_or_else(|| "No track selected".to_owned(), str::to_owned);
                    (
                        " osno2 · local playback ",
                        vec![
                            Line::from(state_line),
                            Line::from(session_line),
                            Line::from(format!("UI: {}", status.ui)),
                            Line::from(track_line),
                        ],
                        if status.session == "aborted" {
                            Color::Yellow
                        } else {
                            Color::Cyan
                        },
                    )
                }
                Err(error) => (
                    " osno2 · local playback ",
                    vec![
                        Line::from("Model unavailable"),
                        Line::from(error.as_str()),
                        Line::from("Retrying connection…"),
                    ],
                    Color::DarkGray,
                ),
            };

            let area = frame.area();
            let panel = Block::default()
                .title(title)
                .borders(Borders::ALL)
                .border_style(Style::default().fg(color));
            let (art_area, text_area) = content_areas(area);

            frame.render_widget(panel, area);
            frame.render_widget(
                Block::bordered()
                    .title(" ART ")
                    .border_style(Style::default().fg(Color::DarkGray)),
                art_area,
            );
            frame.render_widget(
                Paragraph::new(lines).style(Style::default().fg(Color::White)),
                text_area,
            );
        })?;

        thread::sleep(POLL_INTERVAL);
    }
}

#[cfg(test)]
mod tests {
    use ratatui::layout::Rect;

    use super::{PanelStatus, content_areas, parse_status};

    #[test]
    fn parses_status_snapshot_and_preserves_semicolons_in_track_path() {
        assert_eq!(
            parse_status(
                "state=paused;session=running;ui=connected;track=C:\\Music\\live;set;track=album.flac",
            ),
            Some(PanelStatus {
                state: "paused".to_owned(),
                session: "running".to_owned(),
                ui: "connected".to_owned(),
                track: Some("C:\\Music\\live;set;track=album.flac".to_owned()),
            })
        );
    }

    #[test]
    fn rejects_incomplete_status_snapshots() {
        assert_eq!(parse_status("state=playing"), None);
    }

    #[test]
    fn album_art_remains_square_and_text_gets_remaining_width() {
        let (art, text) = content_areas(Rect::new(0, 0, 120, 8));

        assert_eq!(art.width, 6);
        assert_eq!(art.height, 6);
        assert_eq!(text.x, art.right());
        assert_eq!(text.height, 6);
        assert_eq!(text.width, 112);
    }

    #[test]
    fn horizontal_resize_clips_text_area_without_changing_panel_height() {
        let (art, text) = content_areas(Rect::new(0, 0, 30, 8));

        assert_eq!(art.width, art.height);
        assert_eq!(art.height, 6);
        assert_eq!(text.height, 6);
        assert_eq!(text.width, 22);
    }
}
