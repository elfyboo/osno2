//! Track metadata text: title line, artist–album line.
//!
//! Sits in the right-hand column of the VisualContainer, above the
//! TrackBar. Title falls back to the file name; the second line shows
//! `Artist — Album` when tags exist, else the dimmed full path so the
//! user can still see exactly what is loaded.

use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Paragraph, Widget},
};

use super::panel_status::PanelStatus;

/// Renders the metadata lines for one status snapshot (or the
/// Model-unavailable message when `model_error` is set).
pub struct TrackMetadata<'a> {
    pub panel_status: Option<&'a PanelStatus>,
    pub model_error: Option<&'a str>,
}

impl Widget for TrackMetadata<'_> {
    fn render(self, area: Rect, buffer: &mut Buffer) {
        let lines: Vec<Line> = if let Some(error) = self.model_error {
            vec![
                Line::from(Span::styled(
                    "Model unavailable",
                    Style::default().fg(Color::Yellow),
                )),
                Line::from(Span::styled(
                    format!("{error} — retrying…"),
                    Style::default().fg(Color::DarkGray),
                )),
            ]
        } else {
            match self.panel_status {
                None => vec![Line::from(Span::styled(
                    "No track selected",
                    Style::default().fg(Color::DarkGray),
                ))],
                Some(status) => {
                    let title = status
                        .display_title()
                        .unwrap_or_else(|| "No track selected".to_owned());
                    let mut lines = vec![Line::from(Span::styled(
                        title,
                        Style::default()
                            .fg(Color::White)
                            .add_modifier(Modifier::BOLD),
                    ))];
                    let artist_album = [
                        status.track_artist.as_deref(),
                        status.track_album.as_deref(),
                    ]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<&str>>()
                    .join(" — ");
                    if !artist_album.is_empty() {
                        lines.push(Line::from(Span::styled(
                            artist_album,
                            Style::default().fg(Color::Gray),
                        )));
                        if let Some(track_path) = &status.track_path {
                            lines.push(Line::from(Span::styled(
                                track_path.clone(),
                                Style::default().fg(Color::DarkGray),
                            )));
                        }
                    }
                    lines
                }
            }
        };
        Paragraph::new(lines).render(area, buffer);
    }
}

#[cfg(test)]
mod tests {
    use ratatui::{Terminal, backend::TestBackend, layout::Rect};

    use super::super::panel_status::{PanelPlaybackState, PanelStatus};
    use super::TrackMetadata;

    fn render_metadata(
        panel_status: Option<&PanelStatus>,
        model_error: Option<&str>,
        width: u16,
    ) -> String {
        let backend = TestBackend::new(width, 4);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                frame.render_widget(
                    TrackMetadata {
                        panel_status,
                        model_error,
                    },
                    Rect::new(0, 0, width, 4),
                );
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        (0..4)
            .map(|row| {
                (0..width)
                    .map(|column| buffer[(column, row)].symbol().to_owned())
                    .collect::<Vec<_>>()
                    .join("")
                    .trim_end()
                    .to_owned()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn status_with(path: &str) -> PanelStatus {
        PanelStatus {
            playback_state: PanelPlaybackState::Playing,
            shell_is_running: true,
            ui_is_connected: true,
            position_seconds: 0,
            duration_seconds: 0,
            track_title: None,
            track_artist: None,
            track_album: None,
            track_path: Some(path.to_owned()),
        }
    }

    #[test]
    fn falls_back_to_the_file_name_when_no_title_tag_exists() {
        let status = status_with(r"D:\Audio\OPERATOR OF THE END.wav");
        let rendered = render_metadata(Some(&status), None, 60);

        assert!(rendered.contains("OPERATOR OF THE END.wav"), "{rendered}");
    }

    #[test]
    fn probed_title_and_artist_album_take_precedence_over_the_path() {
        let mut status = status_with(r"D:\Audio\file.wav");
        status.track_title = Some("Blue in Green".to_owned());
        status.track_artist = Some("Miles Davis".to_owned());
        status.track_album = Some("Kind of Blue".to_owned());
        let rendered = render_metadata(Some(&status), None, 60);

        assert!(rendered.contains("Blue in Green"), "{rendered}");
        assert!(
            rendered.contains("Miles Davis — Kind of Blue"),
            "{rendered}"
        );
    }
}
