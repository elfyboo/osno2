//! Spectrum analysis for the VisualBox visualizer.
//!
//! A small, pure, hardware-free analyzer: interleaved PCM in, sixteen
//! log-spaced band levels (0–255) out. The Playback decoder worker feeds
//! it resampled output-rate samples and publishes each produced frame;
//! the UI process only ever sees band levels, never raw audio.

use std::sync::Arc;

use rustfft::{Fft, FftPlanner, num_complex::Complex};

/// Number of frequency bands published to the UI.
pub const SPECTRUM_BAND_COUNT: usize = 16;
/// FFT window size in mono samples. 1024 frames is ~21 ms at 48 kHz,
/// so a full window arrives roughly every other decoded chunk.
pub const SPECTRUM_FFT_SIZE: usize = 1024;
const LOWEST_BAND_HZ: f64 = 20.0;
const LEVEL_DECAY_PER_FRAME: f32 = 0.82;

/// Streaming spectrum analyzer over mono-mixed samples.
pub struct SpectrumAnalyzer {
    fft: Arc<dyn Fft<f32>>,
    mono_buffer: Vec<f32>,
    fft_scratch: Vec<Complex<f32>>,
    previous_band_levels: [u8; SPECTRUM_BAND_COUNT],
    sample_rate_hz: u32,
}

impl SpectrumAnalyzer {
    pub fn new(sample_rate_hz: u32) -> Self {
        let mut planner = FftPlanner::new();
        let fft = planner.plan_fft_forward(SPECTRUM_FFT_SIZE);
        Self {
            fft,
            mono_buffer: Vec::with_capacity(SPECTRUM_FFT_SIZE),
            fft_scratch: vec![Complex::new(0.0, 0.0); SPECTRUM_FFT_SIZE],
            previous_band_levels: [0; SPECTRUM_BAND_COUNT],
            sample_rate_hz,
        }
    }

    /// Downmixes and buffers interleaved samples. Returns band levels
    /// once a full FFT window has accumulated, otherwise `None`.
    pub fn push_interleaved_samples(
        &mut self,
        interleaved_samples: &[f32],
        channel_count: usize,
    ) -> Option<[u8; SPECTRUM_BAND_COUNT]> {
        if channel_count == 0 {
            return None;
        }
        for frame in interleaved_samples.chunks_exact(channel_count) {
            let mono_sample = frame.iter().sum::<f32>() / channel_count as f32;
            self.mono_buffer.push(mono_sample);
        }
        if self.mono_buffer.len() < SPECTRUM_FFT_SIZE {
            return None;
        }
        // Analyze the newest full window, then drop everything before
        // it. The window itself stays buffered as overlap for the next
        // hop; the buffer therefore never grows past one window plus
        // the newest chunk.
        let window_start = self.mono_buffer.len() - SPECTRUM_FFT_SIZE;
        let analysis_window = self.mono_buffer[window_start..].to_vec();
        self.mono_buffer.drain(..window_start);
        Some(self.analyze_window(&analysis_window))
    }

    fn analyze_window(&mut self, mono_samples: &[f32]) -> [u8; SPECTRUM_BAND_COUNT] {
        // Hann window to reduce spectral leakage between bands.
        let mut fft_input: Vec<Complex<f32>> = mono_samples
            .iter()
            .enumerate()
            .map(|(index, &sample)| {
                let hann_coefficient = 0.5
                    - 0.5
                        * (2.0 * std::f32::consts::PI * index as f32
                            / (SPECTRUM_FFT_SIZE - 1) as f32)
                            .cos();
                Complex::new(sample * hann_coefficient, 0.0)
            })
            .collect();
        self.fft
            .process_with_scratch(&mut fft_input, &mut self.fft_scratch);

        let magnitude_at_bin = |bin_index: usize| -> f32 {
            fft_input[bin_index].norm() / (SPECTRUM_FFT_SIZE as f32 * 0.5)
        };

        let highest_frequency_hz = (self.sample_rate_hz / 2) as f64;
        let mut band_levels = [0u8; SPECTRUM_BAND_COUNT];
        for (band_index, band_level) in band_levels.iter_mut().enumerate() {
            let band_low_hz = LOWEST_BAND_HZ
                * (highest_frequency_hz / LOWEST_BAND_HZ)
                    .powf(band_index as f64 / SPECTRUM_BAND_COUNT as f64);
            let band_high_hz = LOWEST_BAND_HZ
                * (highest_frequency_hz / LOWEST_BAND_HZ)
                    .powf((band_index + 1) as f64 / SPECTRUM_BAND_COUNT as f64);
            let first_bin =
                (band_low_hz * SPECTRUM_FFT_SIZE as f64 / self.sample_rate_hz as f64) as usize;
            let last_bin = ((band_high_hz * SPECTRUM_FFT_SIZE as f64 / self.sample_rate_hz as f64)
                as usize)
                .max(first_bin + 1)
                .min(SPECTRUM_FFT_SIZE / 2);
            let peak_magnitude = (first_bin..last_bin)
                .map(magnitude_at_bin)
                .fold(0.0f32, f32::max);
            // Square-root scaling: perceived loudness is logarithmic-ish,
            // and it keeps quiet passages visible instead of pinned to 0.
            let normalized_level = (peak_magnitude * 2.0).sqrt().clamp(0.0, 1.0);
            let new_level = (normalized_level * u8::MAX as f32) as u8;
            let decayed_previous =
                (self.previous_band_levels[band_index] as f32 * LEVEL_DECAY_PER_FRAME) as u8;
            *band_level = new_level.max(decayed_previous);
        }
        self.previous_band_levels = band_levels;
        band_levels
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine_wave_samples(frequency_hz: f64, sample_rate_hz: u32, frame_count: usize) -> Vec<f32> {
        (0..frame_count)
            .map(|frame_index| {
                (2.0 * std::f64::consts::PI * frequency_hz * frame_index as f64
                    / sample_rate_hz as f64)
                    .sin() as f32
            })
            .collect()
    }

    #[test]
    fn silence_produces_zero_levels() {
        let mut analyzer = SpectrumAnalyzer::new(48_000);
        let silence = vec![0.0; SPECTRUM_FFT_SIZE * 2];

        let levels = analyzer
            .push_interleaved_samples(&silence, 1)
            .expect("a full window produces levels");

        assert_eq!(levels, [0; SPECTRUM_BAND_COUNT]);
    }

    #[test]
    fn a_low_sine_lights_up_a_low_band_more_than_a_high_band() {
        let mut analyzer = SpectrumAnalyzer::new(48_000);
        let low_sine = sine_wave_samples(100.0, 48_000, SPECTRUM_FFT_SIZE);

        let levels = analyzer
            .push_interleaved_samples(&low_sine, 1)
            .expect("a full window produces levels");

        let peak_band = levels
            .iter()
            .position(|&level| level == *levels.iter().max().unwrap())
            .expect("some band is loudest");
        // A 100 Hz tone in a 1024-point window (~2 cycles, Hann leakage
        // spreading upward) peaks in the low half, not pin-pointed.
        assert!(
            peak_band < SPECTRUM_BAND_COUNT / 2,
            "peak band {peak_band} in {levels:?}"
        );
        assert!(
            levels[peak_band] > 100,
            "tone should be clearly visible: {levels:?}"
        );
        assert!(
            levels[SPECTRUM_BAND_COUNT - 1] < levels[peak_band] / 4,
            "highest band should be quiet for a 100 Hz tone: {levels:?}"
        );
    }

    #[test]
    fn levels_decay_after_the_signal_stops() {
        let mut analyzer = SpectrumAnalyzer::new(48_000);
        let loud_sine = sine_wave_samples(440.0, 48_000, SPECTRUM_FFT_SIZE);
        let loud_levels = analyzer
            .push_interleaved_samples(&loud_sine, 1)
            .expect("loud window produces levels");

        let silence = vec![0.0; SPECTRUM_FFT_SIZE];
        let decayed_levels = analyzer
            .push_interleaved_samples(&silence, 1)
            .expect("silent window produces levels");

        for band_index in 0..SPECTRUM_BAND_COUNT {
            assert!(
                decayed_levels[band_index] <= loud_levels[band_index],
                "band {band_index} should decay after the signal stops"
            );
        }
    }

    #[test]
    fn partial_windows_produce_no_levels_until_full() {
        let mut analyzer = SpectrumAnalyzer::new(48_000);

        assert_eq!(
            analyzer.push_interleaved_samples(&[0.5; SPECTRUM_FFT_SIZE - 1], 1),
            None
        );
        assert!(
            analyzer.push_interleaved_samples(&[0.5], 1).is_some(),
            "the completing sample produces a frame"
        );
    }
}
