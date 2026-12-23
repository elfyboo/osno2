//! The playback row: transport icon, progress bar, elapsed/total times.
//!
//! One row, rendered as a single line of spans. Position and duration
//! come from Playback's reported counters; unknown duration shows as
//! `-:--` rather than a fabricated total.

use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Style},
    text::{Line, Span},
    widgets::Widget,
};

use super::panel_status::{PanelPlaybackState, PanelStatus};

/// Renders transport state + progress for one status snapshot.
pub struct TrackBar<'a> {
    pub panel_status: Option<&'a PanelStatus>,
}

/// Formats a whole-second count as `m:ss`, or `h:mm:ss` past an hour.
pub fn format_clock(total_seconds: u64) -> String {
    let seconds = total_seconds % 60;
    let total_minutes = total_seconds / 60;
    if total_minutes >= 60 {
        format!(
            "{}:{:02}:{:02}",
            total_minutes / 60,
            total_minutes % 60,
            seconds
        )
    } else {
        format!("{total_minutes}:{seconds:02}")
    }
}

impl Widget for TrackBar<'_> {
    fn render(self, area: Rect, buffer: &mut Buffer) {
        if area.is_empty() {
            return;
        }
        let (icon, icon_color) = match self.panel_status.map(|s| s.playback_state) {
            Some(PanelPlaybackState::Playing) => ("▶", Color::Green),
            Some(PanelPlaybackState::Paused) => ("❚❚", Color::Yellow),
            _ => ("■", Color::DarkGray),
        };
        let position_seconds = self.panel_status.map_or(0, |s| s.position_seconds);
        let duration_seconds = self.panel_status.map_or(0, |s| s.duration_seconds);
        let duration_text = if duration_seconds > 0 {
            format_clock(duration_seconds)
        } else {
            "-:--".to_owned()
        };
        let times_text = format!("{} / {}", format_clock(position_seconds), duration_text);

        let track_area_width = area.width.saturating_sub(
            4 /* icon + space */ + times_text.len() as u16 + 1, /* space */
        );
        let filled_cells = if duration_seconds > 0 && track_area_width > 0 {
            (position_seconds * u64::from(track_area_width) / duration_seconds)
                .min(u64::from(track_area_width)) as usize
        } else {
            0
        };
        let mut track_text = String::with_capacity(track_area_width as usize);
        for cell_index in 0..track_area_width as usize {
            track_text.push(if cell_index < filled_cells {
                '━'
            } else if cell_index == filled_cells && duration_seconds > 0 {
                '●'
            } else {
                '┄'
            });
        }

        let line = Line::from(vec![
            Span::styled(icon, Style::default().fg(icon_color)),
            Span::raw(" "),
            Span::styled(track_text, Style::default().fg(Color::Cyan)),
            Span::raw(" "),
            Span::styled(times_text, Style::default().fg(Color::DarkGray)),
        ]);
        buffer.set_line(area.x, area.y, &line, area.width);
    }
}

#[cfg(test)]
mod tests {
    use ratatui::{Terminal, backend::TestBackend, layout::Rect};

    use super::super::panel_status::{PanelPlaybackState, PanelStatus};
    use super::TrackBar;

    fn render_track_bar(panel_status: Option<&PanelStatus>, width: u16) -> ratatui::buffer::Buffer {
        let backend = TestBackend::new(width, 1);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                frame.render_widget(TrackBar { panel_status }, Rect::new(0, 0, width, 1));
            })
            .unwrap();
        terminal.backend().buffer().clone()
    }

    fn playing_status() -> PanelStatus {
        PanelStatus {
            playback_state: PanelPlaybackState::Playing,
            shell_is_running: true,
            ui_is_connected: true,
            position_seconds: 30,
            duration_seconds: 60,
            track_title: None,
            track_artist: None,
            track_album: None,
            track_path: Some("song.wav".to_owned()),
        }
    }

    #[test]
    fn knob_sits_at_halfway_for_a_half_played_track() {
        let status = playing_status();
        let buffer = render_track_bar(Some(&status), 40);
        let rendered: String = (0..40)
            .map(|x| buffer[(x, 0)].symbol().to_owned())
            .collect::<Vec<_>>()
            .join("");

        assert!(rendered.contains('▶'), "{rendered}");
        assert!(rendered.contains("0:30 / 1:00"), "{rendered}");
        let knob_index = rendered
            .chars()
            .position(|c| c == '●')
            .expect("knob present");
        // Icon(1) + space(1) then the track; halfway through the track
        // area the knob should sit near the middle of the 40-wide row.
        assert!(
            (13..=15).contains(&knob_index),
            "knob at {knob_index} in: {rendered}"
        );
    }

    #[test]
    fn unknown_duration_renders_a_dash_placeholder() {
        let mut status = playing_status();
        status.duration_seconds = 0;
        let buffer = render_track_bar(Some(&status), 40);
        let rendered: String = (0..40)
            .map(|x| buffer[(x, 0)].symbol().to_owned())
            .collect::<Vec<_>>()
            .join("");

        assert!(rendered.contains("-:--"), "{rendered}");
    }

    #[test]
    fn clock_formatting() {
        assert_eq!(super::format_clock(0), "0:00");
        assert_eq!(super::format_clock(65), "1:05");
        assert_eq!(super::format_clock(3661), "1:01:01");
    }
}
