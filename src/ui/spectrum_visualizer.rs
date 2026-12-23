//! Spectrum bars inside the VisualBox.
//!
//! Sixteen analyzer bands are pooled (max) down to however many cell
//! columns the VisualBox actually has, then drawn as bottom-up block
//! columns. Color ramps dark grey → cyan → white with height so quiet
//! bands stay quiet-looking and loud bands brighten.

use ratatui::{buffer::Buffer, layout::Rect, style::Color, widgets::Widget};

use crate::alpha::spectrum::SPECTRUM_BAND_COUNT;

/// Renders spectrum band levels as vertical bars filling `area`.
pub struct SpectrumVisualizer<'a> {
    pub band_levels: &'a [u8; SPECTRUM_BAND_COUNT],
}

impl Widget for SpectrumVisualizer<'_> {
    fn render(self, area: Rect, buffer: &mut Buffer) {
        if area.is_empty() {
            return;
        }
        for column_index in 0..area.width {
            let band_level = self.pooled_band_level(column_index, area.width);
            let filled_rows =
                (u32::from(band_level) * u32::from(area.height) / u32::from(u8::MAX)) as u16;
            for row_offset in 0..filled_rows {
                let y = area.bottom() - 1 - row_offset;
                let height_fraction = (row_offset + 1) as f32 / area.height.max(1) as f32;
                let cell = &mut buffer[(area.x + column_index, y)];
                cell.set_char('█');
                cell.set_fg(bar_color(height_fraction));
            }
        }
    }
}

impl SpectrumVisualizer<'_> {
    /// Max-pools the analyzer bands into `column_count` display columns.
    fn pooled_band_level(&self, column_index: u16, column_count: u16) -> u8 {
        let first_band = column_index as usize * SPECTRUM_BAND_COUNT / column_count as usize;
        let last_band = ((column_index + 1) as usize * SPECTRUM_BAND_COUNT / column_count as usize)
            .max(first_band + 1)
            .min(SPECTRUM_BAND_COUNT);
        self.band_levels[first_band..last_band]
            .iter()
            .max()
            .copied()
            .unwrap_or(0)
    }
}

fn bar_color(height_fraction: f32) -> Color {
    if height_fraction < 0.5 {
        Color::DarkGray
    } else if height_fraction < 0.8 {
        Color::Cyan
    } else {
        Color::White
    }
}

#[cfg(test)]
mod tests {
    use ratatui::{Terminal, backend::TestBackend, layout::Rect};

    use super::SpectrumVisualizer;
    use crate::alpha::spectrum::SPECTRUM_BAND_COUNT;

    fn render_levels(
        band_levels: [u8; SPECTRUM_BAND_COUNT],
        width: u16,
        height: u16,
    ) -> ratatui::buffer::Buffer {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                frame.render_widget(
                    SpectrumVisualizer {
                        band_levels: &band_levels,
                    },
                    Rect::new(0, 0, width, height),
                );
            })
            .unwrap();
        terminal.backend().buffer().clone()
    }

    #[test]
    fn loudest_band_fills_its_column_and_silent_bands_stay_empty() {
        let mut band_levels = [0u8; SPECTRUM_BAND_COUNT];
        band_levels[0] = u8::MAX;
        let buffer = render_levels(band_levels, 16, 4);

        for row in 0..4 {
            assert_eq!(buffer[(0, row)].symbol(), "█", "column 0 row {row}");
            assert_eq!(buffer[(15, row)].symbol(), " ", "column 15 row {row}");
        }
    }

    #[test]
    fn bands_pool_down_to_narrower_widths() {
        let mut band_levels = [0u8; SPECTRUM_BAND_COUNT];
        band_levels[15] = u8::MAX;
        let buffer = render_levels(band_levels, 4, 2);

        assert_eq!(
            buffer[(3, 1)].symbol(),
            "█",
            "last pooled column carries the top band"
        );
        assert_eq!(buffer[(0, 1)].symbol(), " ");
    }
}
