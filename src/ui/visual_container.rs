//! The VisualContainer: root layout of the top pane.
//!
//! Everything non-terminal lives here. The container itself draws
//! exactly one border — the full-width bottom rule — and composes:
//! VisualBox (left, pixel-square), TrackMetadata (right column),
//! TrackBar (transport row), and StatusIndicators overlaid on the
//! border row's right end.

use std::time::Duration;

use ratatui::{
    buffer::Buffer,
    layout::{Constraint, Layout, Rect},
    style::Color,
    text::{Line, Span},
    widgets::Widget,
};

use super::{
    panel_status::PanelStatus,
    status_indicators::StatusIndicators,
    track_bar::TrackBar,
    track_metadata::TrackMetadata,
    visual_box::{VisualBox, VisualBoxContent},
};
use crate::alpha::spectrum::SPECTRUM_BAND_COUNT;

/// Root widget for the whole top pane. Constructed fresh each frame
/// from the latest snapshot/error, spectrum levels, and elapsed time.
pub struct VisualContainer<'a> {
    pub panel_status: Option<&'a PanelStatus>,
    /// Set when the Model could not be reached on the last poll.
    pub model_error: Option<&'a str>,
    /// Latest spectrum frame, only while playback reports Playing.
    pub spectrum_band_levels: Option<&'a [u8; SPECTRUM_BAND_COUNT]>,
    pub animation_elapsed: Duration,
}

/// Cell width of the VisualBox for a given main-area height.
///
/// Terminal cells are roughly twice as tall as wide, so a visually
/// square box needs about twice as many columns as rows. Clamped so
/// the metadata column always keeps a usable share of narrow panes.
pub fn visual_box_width(main_area_height: u16, total_width: u16) -> u16 {
    let pixel_square_width = main_area_height.saturating_mul(2);
    let widest_allowed = (total_width / 2).max(6);
    pixel_square_width.min(widest_allowed).min(total_width)
}

impl Widget for VisualContainer<'_> {
    fn render(self, area: Rect, buffer: &mut Buffer) {
        if area.is_empty() {
            return;
        }
        if area.height < 3 || area.width < 12 {
            // Degenerate pane: keep the metadata readable, skip layout.
            TrackMetadata {
                panel_status: self.panel_status,
                model_error: self.model_error,
            }
            .render(area, buffer);
            return;
        }

        let rows = Layout::vertical([
            Constraint::Min(0),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .split(area);
        let (main_area, track_bar_area, border_area) = (rows[0], rows[1], rows[2]);

        let box_width = visual_box_width(main_area.height, area.width);
        let columns = Layout::horizontal([Constraint::Length(box_width), Constraint::Min(0)])
            .split(main_area);

        let visual_box_content = match (self.panel_status, self.spectrum_band_levels) {
            (Some(status), Some(band_levels)) if status.is_playing() => {
                VisualBoxContent::Spectrum { band_levels }
            }
            _ => VisualBoxContent::Shimmer {
                animation_elapsed: self.animation_elapsed,
            },
        };
        VisualBox {
            content: visual_box_content,
        }
        .render(columns[0], buffer);

        TrackMetadata {
            panel_status: self.panel_status,
            model_error: self.model_error,
        }
        .render(columns[1], buffer);

        TrackBar {
            panel_status: self.panel_status,
        }
        .render(track_bar_area, buffer);

        // The one border: full width, bottom row only.
        let border_color = match (self.model_error, self.panel_status) {
            (Some(_), _) => Color::DarkGray,
            (_, Some(status)) if !status.shell_is_running => Color::Yellow,
            (_, Some(status)) if status.is_playing() => Color::Cyan,
            _ => Color::DarkGray,
        };
        let border_line = Line::from(Span::styled(
            "─".repeat(border_area.width as usize),
            ratatui::style::Style::default().fg(border_color),
        ));
        buffer.set_line(
            border_area.x,
            border_area.y,
            &border_line,
            border_area.width,
        );

        // Indicators overlay the border row's right end.
        StatusIndicators {
            panel_status: self.panel_status,
            model_is_available: self.model_error.is_none(),
        }
        .render(border_area, buffer);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use ratatui::{Terminal, backend::TestBackend, layout::Rect};

    use super::super::panel_status::{PanelPlaybackState, PanelStatus};
    use super::{VisualContainer, visual_box_width};

    fn stopped_status() -> PanelStatus {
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

    fn render_container(status: &PanelStatus, width: u16, height: u16) -> ratatui::buffer::Buffer {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                frame.render_widget(
                    VisualContainer {
                        panel_status: Some(status),
                        model_error: None,
                        spectrum_band_levels: None,
                        animation_elapsed: Duration::from_millis(400),
                    },
                    Rect::new(0, 0, width, height),
                );
            })
            .unwrap();
        terminal.backend().buffer().clone()
    }

    #[test]
    fn only_the_bottom_row_is_a_border() {
        let status = stopped_status();
        let buffer = render_container(&status, 40, 6);

        for column in 0..37 {
            assert_eq!(
                buffer[(column, 5)].symbol(),
                "─",
                "bottom border column {column}"
            );
        }
        // The last three cells are the status indicator dots.
        assert_eq!(buffer[(37, 5)].symbol(), "●");
        assert_eq!(buffer[(39, 5)].symbol(), "●");
        for column in 0..40 {
            assert_ne!(
                buffer[(column, 0)].symbol(),
                "─",
                "no top border at column {column}"
            );
        }
    }

    #[test]
    fn visual_box_is_pixel_square_and_clamped_on_narrow_panes() {
        // 8-row main area -> 16 cells wide (cells are ~1:2 w:h).
        assert_eq!(visual_box_width(8, 120), 16);
        // Narrow pane: metadata column keeps at least half.
        assert_eq!(visual_box_width(8, 20), 10);
        assert_eq!(visual_box_width(8, 8), 6);
    }
}
