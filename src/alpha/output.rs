//! CPAL audio output fed by a decoder worker thread.
//!
//! Decoding, channel mapping, and resampling happen on a named worker
//! thread pushing into a bounded lock-free ring; the CPAL callback only
//! pops prepared samples (or emits silence while paused/stopped). The
//! callback never decodes, allocates, or performs I/O.

use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use cpal::{
    FromSample, SampleFormat, SizedSample,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use ringbuf::{
    HeapCons, HeapProd, HeapRb,
    traits::{Consumer, Producer, Split},
};
use thiserror::Error;

use super::{
    decoder::{AudioDecoder as FileDecoder, DecodeError, TrackMetadata},
    ipc::{VisualizerPublisher, create_visualizer_publisher},
    spectrum::SpectrumAnalyzer,
    state::PlaybackStatus,
};

const STATE_STOPPED: u8 = 0;
const STATE_PAUSED: u8 = 1;
const STATE_PLAYING: u8 = 2;
const RING_BUFFER_SAMPLES: usize = 65_536;

/// Errors from configuring or running the local audio output.
#[derive(Debug, Error)]
pub enum OutputError {
    #[error("no default audio output device is available")]
    NoOutputDevice,
    #[error("failed to query the default audio output configuration: {0}")]
    DefaultConfig(#[from] cpal::DefaultStreamConfigError),
    #[error("unsupported CPAL output sample format: {0:?}")]
    UnsupportedSampleFormat(SampleFormat),
    #[error("failed to build the CPAL output stream: {0}")]
    BuildStream(#[from] cpal::BuildStreamError),
    #[error("failed to start the CPAL output stream: {0}")]
    PlayStream(#[from] cpal::PlayStreamError),
    #[error("failed to start the decoder worker: {0}")]
    WorkerSpawn(#[from] std::io::Error),
    #[error(transparent)]
    Decode(#[from] DecodeError),
    #[error("invalid audio format: {0}")]
    InvalidAudioFormat(&'static str),
    #[error("cannot map {source_channels} source channels to {output_channels} output channels")]
    UnsupportedChannelMapping {
        source_channels: usize,
        output_channels: usize,
    },
    #[error("source sample rate changed during playback ({expected} Hz to {actual} Hz)")]
    SourceSampleRateChanged { expected: u32, actual: u32 },
}

/// CPAL output backed by a decoder worker and a bounded lock-free SPSC ring.
///
/// The callback only pops already-prepared samples and converts them to the
/// device format. File decoding, channel mapping, and resampling happen on a
/// separate worker thread.
pub struct AudioOutput {
    device: cpal::Device,
    config: cpal::StreamConfig,
    sample_format: SampleFormat,
    output_sample_rate: u32,
    output_channels: usize,
    stream: Option<cpal::Stream>,
    control: Option<Arc<PlaybackControl>>,
    worker: Option<JoinHandle<()>>,
    current_track_metadata: Option<TrackMetadata>,
}

impl AudioOutput {
    /// Opens the default CPAL output device and captures its default config.
    pub fn new() -> Result<Self, OutputError> {
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or(OutputError::NoOutputDevice)?;
        let supported_config = device.default_output_config()?;
        let sample_format = supported_config.sample_format();
        if !supports_sample_format(sample_format) {
            return Err(OutputError::UnsupportedSampleFormat(sample_format));
        }

        let config = supported_config.config();
        let output_sample_rate = config.sample_rate;
        let output_channels = usize::from(config.channels);
        if output_sample_rate == 0 || output_channels == 0 {
            return Err(OutputError::InvalidAudioFormat(
                "the output device reported a zero sample rate or channel count",
            ));
        }

        Ok(Self {
            device,
            config,
            sample_format,
            output_sample_rate,
            output_channels,
            stream: None,
            control: None,
            worker: None,
            current_track_metadata: None,
        })
    }

    /// Starts streaming a local file. If opening the new file fails, any
    /// current playback is left running.
    pub fn start(&mut self, path: &Path) -> Result<(), OutputError> {
        self.start_with_initial_state(path, STATE_PLAYING)
    }

    /// Prepares a track and output stream without emitting audio.
    pub fn start_paused(&mut self, path: &Path) -> Result<(), OutputError> {
        self.start_with_initial_state(path, STATE_PAUSED)
    }

    fn start_with_initial_state(
        &mut self,
        path: &Path,
        initial_state: u8,
    ) -> Result<(), OutputError> {
        let decoder = FileDecoder::open(path)?;
        let track_metadata = decoder.metadata().clone();
        self.stop();

        let control = Arc::new(PlaybackControl::new(initial_state));
        let (mut producer, consumer) = HeapRb::<f32>::new(RING_BUFFER_SAMPLES).split();
        let stream = self.build_stream(consumer, Arc::clone(&control))?;
        stream.play()?;

        let output_sample_rate = self.output_sample_rate;
        let output_channels = self.output_channels;
        let worker_control = Arc::clone(&control);
        let worker = thread::Builder::new()
            .name("osno2-audio-decoder".to_owned())
            .spawn(move || {
                // Created on the worker thread: iceoryx2 publishers are
                // not Send. The visualizer is an observability
                // side-channel, never a playback dependency — if the
                // topic cannot be created, decode runs unpublished.
                let visualizer_publisher =
                    create_visualizer_publisher(super::ipc::VISUALIZER_SERVICE_NAME).ok();
                decode_to_ring(
                    decoder,
                    &mut producer,
                    output_sample_rate,
                    output_channels,
                    worker_control,
                    visualizer_publisher,
                );
            })?;

        self.stream = Some(stream);
        self.control = Some(control);
        self.worker = Some(worker);
        self.current_track_metadata = Some(track_metadata);
        Ok(())
    }

    /// Pauses consumption while the CPAL callback continues emitting silence.
    pub fn pause(&self) {
        if let Some(control) = &self.control {
            let _ = control.state.compare_exchange(
                STATE_PLAYING,
                STATE_PAUSED,
                Ordering::AcqRel,
                Ordering::Acquire,
            );
        }
    }

    /// Resumes consumption from the samples retained in the bounded ring.
    pub fn resume(&self) {
        if let Some(control) = &self.control {
            let _ = control.state.compare_exchange(
                STATE_PAUSED,
                STATE_PLAYING,
                Ordering::AcqRel,
                Ordering::Acquire,
            );
        }
    }

    /// Stops output, drops queued samples, and joins the decoder worker.
    pub fn stop(&mut self) {
        if let Some(control) = &self.control {
            control.state.store(STATE_STOPPED, Ordering::Release);
        }

        drop(self.stream.take());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        self.control = None;
        self.current_track_metadata = None;
    }

    /// Metadata probed from the currently loaded track, if any.
    pub fn metadata(&self) -> Option<&TrackMetadata> {
        self.current_track_metadata.as_ref()
    }

    /// Playback position in whole seconds (samples actually consumed
    /// by the CPAL callback, so pauses do not advance it).
    pub fn position_seconds(&self) -> u64 {
        let Some(control) = &self.control else {
            return 0;
        };
        let samples_per_second = u64::from(self.output_sample_rate) * self.output_channels as u64;
        if samples_per_second == 0 {
            return 0;
        }
        control.samples_consumed.load(Ordering::Relaxed) / samples_per_second
    }

    /// Total track duration in whole seconds, 0 when unknown.
    pub fn duration_seconds(&self) -> u64 {
        self.current_track_metadata
            .as_ref()
            .and_then(|metadata| metadata.duration_seconds)
            .unwrap_or(0)
    }

    pub fn status(&self) -> PlaybackStatus {
        let Some(control) = &self.control else {
            return PlaybackStatus::Stopped;
        };
        if control.failed.load(Ordering::Acquire) || control.complete.load(Ordering::Acquire) {
            return PlaybackStatus::Stopped;
        }
        match control.state.load(Ordering::Acquire) {
            STATE_PLAYING => PlaybackStatus::Playing,
            STATE_PAUSED => PlaybackStatus::Paused,
            _ => PlaybackStatus::Stopped,
        }
    }

    /// Returns true once EOF was decoded and every queued sample was consumed.
    pub fn is_complete(&self) -> bool {
        self.control
            .as_ref()
            .is_some_and(|control| control.complete.load(Ordering::Acquire))
    }

    /// Returns whether the decoder worker or CPAL has reported a runtime error.
    pub fn has_failed(&self) -> bool {
        self.control
            .as_ref()
            .is_some_and(|control| control.failed.load(Ordering::Acquire))
    }

    /// Returns the most recent worker or stream error, if one was reported.
    pub fn last_error(&self) -> Option<String> {
        let control = self.control.as_ref()?;
        control
            .error
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn build_stream(
        &self,
        consumer: HeapCons<f32>,
        control: Arc<PlaybackControl>,
    ) -> Result<cpal::Stream, OutputError> {
        match self.sample_format {
            SampleFormat::I8 => {
                build_typed_stream::<i8>(&self.device, &self.config, consumer, control)
            }
            SampleFormat::I16 => {
                build_typed_stream::<i16>(&self.device, &self.config, consumer, control)
            }
            SampleFormat::I24 => {
                build_typed_stream::<cpal::I24>(&self.device, &self.config, consumer, control)
            }
            SampleFormat::I32 => {
                build_typed_stream::<i32>(&self.device, &self.config, consumer, control)
            }
            SampleFormat::I64 => {
                build_typed_stream::<i64>(&self.device, &self.config, consumer, control)
            }
            SampleFormat::U8 => {
                build_typed_stream::<u8>(&self.device, &self.config, consumer, control)
            }
            SampleFormat::U16 => {
                build_typed_stream::<u16>(&self.device, &self.config, consumer, control)
            }
            SampleFormat::U24 => {
                build_typed_stream::<cpal::U24>(&self.device, &self.config, consumer, control)
            }
            SampleFormat::U32 => {
                build_typed_stream::<u32>(&self.device, &self.config, consumer, control)
            }
            SampleFormat::U64 => {
                build_typed_stream::<u64>(&self.device, &self.config, consumer, control)
            }
            SampleFormat::F32 => {
                build_typed_stream::<f32>(&self.device, &self.config, consumer, control)
            }
            SampleFormat::F64 => {
                build_typed_stream::<f64>(&self.device, &self.config, consumer, control)
            }
            _ => Err(OutputError::UnsupportedSampleFormat(self.sample_format)),
        }
    }
}

impl Drop for AudioOutput {
    fn drop(&mut self) {
        self.stop();
    }
}

struct PlaybackControl {
    state: AtomicU8,
    worker_done: AtomicBool,
    worker_reached_eof: AtomicBool,
    complete: AtomicBool,
    failed: AtomicBool,
    /// Interleaved samples popped by the CPAL callback; the UI derives
    /// playback position from this rather than from decode progress.
    samples_consumed: AtomicU64,
    error: Mutex<Option<String>>,
}

impl PlaybackControl {
    fn new(initial_state: u8) -> Self {
        Self {
            state: AtomicU8::new(initial_state),
            worker_done: AtomicBool::new(false),
            worker_reached_eof: AtomicBool::new(false),
            complete: AtomicBool::new(false),
            failed: AtomicBool::new(false),
            samples_consumed: AtomicU64::new(0),
            error: Mutex::new(None),
        }
    }
}

fn build_typed_stream<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    mut consumer: HeapCons<f32>,
    control: Arc<PlaybackControl>,
) -> Result<cpal::Stream, OutputError>
where
    T: SizedSample + FromSample<f32>,
{
    let callback_control = Arc::clone(&control);
    let error_control = control;
    Ok(device.build_output_stream::<T, _, _>(
        config,
        move |output, _| {
            if callback_control.state.load(Ordering::Acquire) != STATE_PLAYING
                || callback_control.complete.load(Ordering::Acquire)
            {
                output.fill(convert_sample::<T>(0.0));
                return;
            }

            let mut consumed_this_callback: u64 = 0;
            for sample in output {
                match consumer.try_pop() {
                    Some(value) => {
                        *sample = convert_sample::<T>(value);
                        consumed_this_callback += 1;
                    }
                    None => {
                        *sample = convert_sample::<T>(0.0);
                        if callback_control.worker_done.load(Ordering::Acquire)
                            && callback_control.worker_reached_eof.load(Ordering::Acquire)
                        {
                            callback_control.complete.store(true, Ordering::Release);
                        }
                    }
                }
            }
            if consumed_this_callback > 0 {
                callback_control
                    .samples_consumed
                    .fetch_add(consumed_this_callback, Ordering::Relaxed);
            }
        },
        move |error| {
            record_failure(&error_control, format!("CPAL output stream error: {error}"));
        },
        None,
    )?)
}

fn convert_sample<T>(sample: f32) -> T
where
    T: SizedSample + FromSample<f32>,
{
    T::from_sample(sample)
}

fn supports_sample_format(format: SampleFormat) -> bool {
    matches!(
        format,
        SampleFormat::I8
            | SampleFormat::I16
            | SampleFormat::I24
            | SampleFormat::I32
            | SampleFormat::I64
            | SampleFormat::U8
            | SampleFormat::U16
            | SampleFormat::U24
            | SampleFormat::U32
            | SampleFormat::U64
            | SampleFormat::F32
            | SampleFormat::F64
    )
}

const VISUALIZER_PUBLISH_INTERVAL: Duration = Duration::from_millis(33);

fn decode_to_ring(
    mut decoder: FileDecoder,
    producer: &mut HeapProd<f32>,
    output_sample_rate: u32,
    output_channels: usize,
    control: Arc<PlaybackControl>,
    mut visualizer_publisher: Option<VisualizerPublisher>,
) {
    let mut resampler: Option<StreamingResampler> = None;
    let mut spectrum_analyzer = SpectrumAnalyzer::new(output_sample_rate);
    let mut last_visualizer_publish = Instant::now() - VISUALIZER_PUBLISH_INTERVAL;

    loop {
        if control.state.load(Ordering::Acquire) == STATE_STOPPED {
            break;
        }

        match decoder.next_chunk() {
            Ok(Some(chunk)) => {
                if chunk.samples.is_empty() {
                    continue;
                }

                let current_resampler = match &mut resampler {
                    Some(resampler) if resampler.source_rate != chunk.sample_rate => {
                        record_failure(
                            &control,
                            OutputError::SourceSampleRateChanged {
                                expected: resampler.source_rate,
                                actual: chunk.sample_rate,
                            }
                            .to_string(),
                        );
                        break;
                    }
                    Some(resampler) => resampler,
                    None => {
                        let mapped =
                            match map_channels(&chunk.samples, chunk.channels, output_channels) {
                                Ok(mapped) => mapped,
                                Err(error) => {
                                    record_failure(&control, error.to_string());
                                    break;
                                }
                            };
                        let mut new_resampler = match StreamingResampler::new(
                            chunk.sample_rate,
                            output_sample_rate,
                            output_channels,
                        ) {
                            Ok(resampler) => resampler,
                            Err(error) => {
                                record_failure(&control, error.to_string());
                                break;
                            }
                        };
                        let initial_output = match new_resampler.process(&mapped) {
                            Ok(output) => output,
                            Err(error) => {
                                record_failure(&control, error.to_string());
                                break;
                            }
                        };
                        if !push_samples(producer, &initial_output, &control) {
                            break;
                        }
                        publish_visualizer_levels_if_due(
                            &mut spectrum_analyzer,
                            &mut visualizer_publisher,
                            &initial_output,
                            output_channels,
                            &control,
                            &mut last_visualizer_publish,
                        );
                        resampler = Some(new_resampler);
                        continue;
                    }
                };

                let mapped = match map_channels(&chunk.samples, chunk.channels, output_channels) {
                    Ok(mapped) => mapped,
                    Err(error) => {
                        record_failure(&control, error.to_string());
                        break;
                    }
                };
                let output = match current_resampler.process(&mapped) {
                    Ok(output) => output,
                    Err(error) => {
                        record_failure(&control, error.to_string());
                        break;
                    }
                };
                if !push_samples(producer, &output, &control) {
                    break;
                }
                publish_visualizer_levels_if_due(
                    &mut spectrum_analyzer,
                    &mut visualizer_publisher,
                    &output,
                    output_channels,
                    &control,
                    &mut last_visualizer_publish,
                );
            }
            Ok(None) => {
                if let Some(resampler) = &mut resampler {
                    let tail = resampler.finish();
                    if !push_samples(producer, &tail, &control) {
                        break;
                    }
                }
                if control.state.load(Ordering::Acquire) != STATE_STOPPED {
                    control.worker_reached_eof.store(true, Ordering::Release);
                }
                break;
            }
            Err(error) => {
                record_failure(&control, error.to_string());
                break;
            }
        }
    }

    control.worker_done.store(true, Ordering::Release);
}

/// Feeds resampled output-rate samples to the spectrum analyzer and
/// publishes at most once per `VISUALIZER_PUBLISH_INTERVAL`, only while
/// actually playing (paused audio must not animate bars).
fn publish_visualizer_levels_if_due(
    spectrum_analyzer: &mut SpectrumAnalyzer,
    visualizer_publisher: &mut Option<VisualizerPublisher>,
    output_samples: &[f32],
    output_channels: usize,
    control: &PlaybackControl,
    last_visualizer_publish: &mut Instant,
) {
    let Some(band_levels) =
        spectrum_analyzer.push_interleaved_samples(output_samples, output_channels)
    else {
        return;
    };
    if control.state.load(Ordering::Acquire) != STATE_PLAYING {
        return;
    }
    if last_visualizer_publish.elapsed() < VISUALIZER_PUBLISH_INTERVAL {
        return;
    }
    if let Some(publisher) = visualizer_publisher {
        publisher.publish_band_levels(&band_levels);
        *last_visualizer_publish = Instant::now();
    }
}

fn push_samples(producer: &mut HeapProd<f32>, samples: &[f32], control: &PlaybackControl) -> bool {
    for &value in samples {
        let mut pending = value;
        loop {
            if control.state.load(Ordering::Acquire) == STATE_STOPPED {
                return false;
            }
            match producer.try_push(pending) {
                Ok(()) => break,
                Err(value) => {
                    pending = value;
                    thread::sleep(Duration::from_millis(1));
                }
            }
        }
    }
    true
}

fn record_failure(control: &PlaybackControl, message: String) {
    control.failed.store(true, Ordering::Release);
    *control
        .error
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(message);
}

fn map_channels(
    samples: &[f32],
    source_channels: usize,
    output_channels: usize,
) -> Result<Vec<f32>, OutputError> {
    if source_channels == 0 || output_channels == 0 {
        return Err(OutputError::InvalidAudioFormat(
            "source and output channel counts must be non-zero",
        ));
    }
    if samples.len() % source_channels != 0 {
        return Err(OutputError::InvalidAudioFormat(
            "interleaved sample count is not a whole number of frames",
        ));
    }
    if source_channels == output_channels {
        return Ok(samples.to_vec());
    }

    let frames = samples.len() / source_channels;
    let mut mapped = Vec::with_capacity(frames * output_channels);
    if source_channels == 1 {
        for &sample in samples {
            mapped.extend(std::iter::repeat_n(sample, output_channels));
        }
        return Ok(mapped);
    }
    if output_channels == 1 {
        for frame in samples.chunks_exact(source_channels) {
            let average = frame.iter().copied().sum::<f32>() / source_channels as f32;
            mapped.push(average);
        }
        return Ok(mapped);
    }

    Err(OutputError::UnsupportedChannelMapping {
        source_channels,
        output_channels,
    })
}

struct StreamingResampler {
    source_rate: u32,
    output_rate: u32,
    channels: usize,
    next_source_position: f64,
    buffered: Vec<f32>,
}

impl StreamingResampler {
    fn new(source_rate: u32, output_rate: u32, channels: usize) -> Result<Self, OutputError> {
        if source_rate == 0 || output_rate == 0 || channels == 0 {
            return Err(OutputError::InvalidAudioFormat(
                "sample rates and channel count must be non-zero",
            ));
        }
        Ok(Self {
            source_rate,
            output_rate,
            channels,
            next_source_position: 0.0,
            buffered: Vec::new(),
        })
    }

    fn process(&mut self, input: &[f32]) -> Result<Vec<f32>, OutputError> {
        if input.len() % self.channels != 0 {
            return Err(OutputError::InvalidAudioFormat(
                "resampler input is not a whole number of frames",
            ));
        }
        self.buffered.extend_from_slice(input);

        let mut output = Vec::new();
        let available_frames = self.buffered.len() / self.channels;
        while self.next_source_position + 1.0 < available_frames as f64 {
            self.append_interpolated_frame(&mut output, available_frames);
            self.next_source_position += self.source_rate as f64 / self.output_rate as f64;
        }

        let discard_frames =
            (self.next_source_position.floor() as usize).min(available_frames.saturating_sub(1));
        if discard_frames > 0 {
            self.buffered.drain(..discard_frames * self.channels);
            self.next_source_position -= discard_frames as f64;
        }
        Ok(output)
    }

    fn finish(&mut self) -> Vec<f32> {
        let available_frames = self.buffered.len() / self.channels;
        let mut output = Vec::new();
        while available_frames > 0 && self.next_source_position < available_frames as f64 {
            self.append_interpolated_frame(&mut output, available_frames);
            self.next_source_position += self.source_rate as f64 / self.output_rate as f64;
        }
        self.buffered.clear();
        self.next_source_position = 0.0;
        output
    }

    fn append_interpolated_frame(&self, output: &mut Vec<f32>, available_frames: usize) {
        let left_frame = self.next_source_position.floor() as usize;
        let right_frame = (left_frame + 1).min(available_frames - 1);
        let fraction = (self.next_source_position - left_frame as f64) as f32;
        for channel in 0..self.channels {
            let left = self.buffered[left_frame * self.channels + channel];
            let right = self.buffered[right_frame * self.channels + channel];
            output.push(left + (right - left) * fraction);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        OutputError, StreamingResampler, convert_sample, map_channels, supports_sample_format,
    };
    use cpal::SampleFormat;

    #[test]
    fn resamples_across_chunk_boundaries_and_preserves_duration() {
        let mut resampler = StreamingResampler::new(24_000, 48_000, 1).unwrap();
        let mut output = resampler.process(&[0.0, 1.0]).unwrap();
        output.extend(resampler.process(&[2.0, 3.0]).unwrap());
        output.extend(resampler.finish());

        assert_eq!(output.len(), 8);
        let expected = [0.0, 0.5, 1.0, 1.5, 2.0, 2.5, 3.0, 3.0];
        for (actual, expected) in output.iter().zip(expected) {
            assert!((actual - expected).abs() < 1e-6);
        }
    }

    #[test]
    fn downsamples_without_changing_playback_duration() {
        let mut resampler = StreamingResampler::new(48_000, 24_000, 1).unwrap();
        let mut output = resampler.process(&[0.0, 1.0, 2.0, 3.0]).unwrap();
        output.extend(resampler.finish());

        assert_eq!(output, [0.0, 2.0]);
    }

    #[test]
    fn maps_mono_to_multiple_channels_and_downmixes_to_mono() {
        assert_eq!(
            map_channels(&[0.25, -0.5], 1, 2).unwrap(),
            [0.25, 0.25, -0.5, -0.5]
        );
        assert_eq!(
            map_channels(&[1.0, -1.0, 0.5, 0.5], 2, 1).unwrap(),
            [0.0, 0.5]
        );
    }

    #[test]
    fn unsupported_multichannel_remap_is_an_explicit_error() {
        assert!(matches!(
            map_channels(&[0.0; 6], 6, 2),
            Err(OutputError::UnsupportedChannelMapping {
                source_channels: 6,
                output_channels: 2,
            })
        ));
    }

    #[test]
    fn converts_normalized_floats_to_common_cpal_samples() {
        assert_eq!(convert_sample::<i16>(-1.0), i16::MIN);
        assert_eq!(convert_sample::<i16>(1.0), i16::MAX);
        assert_eq!(convert_sample::<u16>(0.0), 1 << 15);
        assert!((convert_sample::<f64>(0.375) - 0.375).abs() < 1e-12);
    }

    #[test]
    fn supports_pcm_formats_and_rejects_dsd_formats() {
        assert!(supports_sample_format(SampleFormat::F32));
        assert!(supports_sample_format(SampleFormat::I16));
        assert!(!supports_sample_format(SampleFormat::DsdU8));
    }
}
