//! Quiet session-health dots for the VisualContainer's bottom-right.
//!
//! Two dots, no labels: shell liveness first, UI liveness second.
//! Green is healthy; yellow means aborted/starting; grey means
//! lost, stopped, or unknown. They sit on the border row so they are
//! always visible without taking a line of their own.

use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Style},
    text::{Line, Span},
    widgets::Widget,
};

use super::panel_status::PanelStatus;

/// Renders the shell/UI indicator dots right-aligned in `area`.
pub struct StatusIndicators<'a> {
    /// `None` when the Model is unreachable (both dots go grey/red).
    pub panel_status: Option<&'a PanelStatus>,
    pub model_is_available: bool,
}

impl Widget for StatusIndicators<'_> {
    fn render(self, area: Rect, buffer: &mut Buffer) {
        if area.is_empty() || area.width < 3 {
            return;
        }
        let (shell_color, ui_color) = if !self.model_is_available {
            (Color::DarkGray, Color::Red)
        } else {
            match self.panel_status {
                Some(status) => {
                    let shell_color = if status.shell_is_running {
                        Color::Green
                    } else {
                        Color::Yellow
                    };
                    let ui_color = if status.ui_is_connected {
                        Color::Green
                    } else {
                        Color::DarkGray
                    };
                    (shell_color, ui_color)
                }
                None => (Color::DarkGray, Color::DarkGray),
            }
        };

        let indicators = Line::from(vec![
            Span::styled("●", Style::default().fg(shell_color)),
            Span::raw(" "),
            Span::styled("●", Style::default().fg(ui_color)),
        ]);
        let indicators_width = 3;
        let indicators_x = area.x + area.width.saturating_sub(indicators_width);
        buffer.set_line(indicators_x, area.y, &indicators, indicators_width);
    }
}

#[cfg(test)]
mod tests {
    use ratatui::{Terminal, backend::TestBackend, layout::Rect, style::Color};

    use super::super::panel_status::{PanelPlaybackState, PanelStatus};
    use super::StatusIndicators;

    fn render_indicators(
        panel_status: Option<&PanelStatus>,
        model_is_available: bool,
    ) -> ratatui::buffer::Buffer {
        let backend = TestBackend::new(20, 1);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                frame.render_widget(
                    StatusIndicators {
                        panel_status,
                        model_is_available,
                    },
                    Rect::new(0, 0, 20, 1),
                );
            })
            .unwrap();
        terminal.backend().buffer().clone()
    }

    fn connected_status() -> PanelStatus {
        PanelStatus {
            playback_state: PanelPlaybackState::Stopped,
            shell_is_running: true,
            ui_is_connected: true,
            position_seconds: 0,
            duration_seconds: 0,
            track_title: None,
            track_artist: None,
            track_album: None,
            track_path: None,
        }
    }

    #[test]
    fn healthy_session_shows_two_green_dots_at_the_right_edge() {
        let status = connected_status();
        let buffer = render_indicators(Some(&status), true);

        assert_eq!(buffer[(17, 0)].symbol(), "●");
        assert_eq!(buffer[(17, 0)].fg, Color::Green);
        assert_eq!(buffer[(19, 0)].symbol(), "●");
        assert_eq!(buffer[(19, 0)].fg, Color::Green);
        assert_eq!(buffer[(0, 0)].symbol(), " ");
    }

    #[test]
    fn aborted_shell_turns_the_first_dot_yellow() {
        let mut status = connected_status();
        status.shell_is_running = false;
        let buffer = render_indicators(Some(&status), true);

        assert_eq!(buffer[(17, 0)].fg, Color::Yellow);
        assert_eq!(buffer[(19, 0)].fg, Color::Green);
    }
}
