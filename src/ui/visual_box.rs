//! The VisualBox: the square tile at the left of the VisualContainer.
//!
//! Content modes, in priority order:
//! - `Spectrum` — live spectrum bars while audio is playing.
//! - `Shimmer` — the default idle animation: slow black-and-white
//!   cells breathing diagonally, deterministic from elapsed time so
//!   no RNG or per-frame state is needed.
//! - `AlbumArt` — reserved for when metadata carries artwork.
//!
//! The box has no border and no label of its own; the cells are the box.

use std::time::Duration;

use ratatui::{buffer::Buffer, layout::Rect, style::Color, widgets::Widget};

use super::spectrum_visualizer::SpectrumVisualizer;
use crate::alpha::spectrum::SPECTRUM_BAND_COUNT;

/// What the VisualBox currently presents.
pub enum VisualBoxContent<'a> {
    Shimmer {
        animation_elapsed: Duration,
    },
    Spectrum {
        band_levels: &'a [u8; SPECTRUM_BAND_COUNT],
    },
}

/// The VisualBox tile widget.
pub struct VisualBox<'a> {
    pub content: VisualBoxContent<'a>,
}

impl Widget for VisualBox<'_> {
    fn render(self, area: Rect, buffer: &mut Buffer) {
        match self.content {
            VisualBoxContent::Spectrum { band_levels } => {
                SpectrumVisualizer { band_levels }.render(area, buffer);
            }
            VisualBoxContent::Shimmer { animation_elapsed } => {
                render_shimmer(area, buffer, animation_elapsed)
            }
        }
    }
}

/// Breathing grayscale cells: two sine fields summed over (x, y, t),
/// thresholded into the block-shade ramp. Deterministic in `elapsed`.
fn render_shimmer(area: Rect, buffer: &mut Buffer, animation_elapsed: Duration) {
    let time_seconds = animation_elapsed.as_secs_f32();
    for row in 0..area.height {
        for column in 0..area.width {
            let wave = (time_seconds * 1.7 + column as f32 * 0.55 + row as f32 * 1.25).sin()
                + (time_seconds * 0.6 - column as f32 * 1.9 + row as f32 * 0.55).sin()
                + (time_seconds * 2.9 + (column + row) as f32 * 0.35).sin();
            let (symbol, foreground) = match wave {
                value if value < -1.8 => (" ", Color::Black),
                value if value < -0.9 => ("░", Color::DarkGray),
                value if value < 0.0 => ("▒", Color::DarkGray),
                value if value < 0.9 => ("▓", Color::Gray),
                _ => ("█", Color::White),
            };
            let cell = &mut buffer[(area.x + column, area.y + row)];
            cell.set_char(symbol.chars().next().unwrap_or(' '));
            cell.set_fg(foreground);
            cell.set_bg(Color::Black);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use ratatui::{Terminal, backend::TestBackend, layout::Rect};

    use super::{VisualBox, VisualBoxContent};
    use crate::alpha::spectrum::SPECTRUM_BAND_COUNT;

    fn render_visual_box(content: VisualBoxContent<'_>) -> ratatui::buffer::Buffer {
        let backend = TestBackend::new(8, 4);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                frame.render_widget(VisualBox { content }, Rect::new(0, 0, 8, 4));
            })
            .unwrap();
        terminal.backend().buffer().clone()
    }

    #[test]
    fn shimmer_is_deterministic_for_a_given_elapsed_time() {
        let first = render_visual_box(VisualBoxContent::Shimmer {
            animation_elapsed: Duration::from_millis(1250),
        });
        let second = render_visual_box(VisualBoxContent::Shimmer {
            animation_elapsed: Duration::from_millis(1250),
        });

        assert_eq!(first, second);
    }

    #[test]
    fn shimmer_animates_over_time() {
        let early = render_visual_box(VisualBoxContent::Shimmer {
            animation_elapsed: Duration::from_millis(0),
        });
        let late = render_visual_box(VisualBoxContent::Shimmer {
            animation_elapsed: Duration::from_millis(1500),
        });

        assert_ne!(early, late, "shimmer cells should move over time");
    }

    #[test]
    fn spectrum_mode_fills_columns_from_the_bottom() {
        let mut band_levels = [0u8; SPECTRUM_BAND_COUNT];
        band_levels[0] = u8::MAX;
        let buffer = render_visual_box(VisualBoxContent::Spectrum {
            band_levels: &band_levels,
        });

        assert_eq!(buffer[(0, 3)].symbol(), "█");
        assert_eq!(buffer[(0, 0)].symbol(), "█");
    }
}
