use std::{fs::File, path::Path};

use symphonia::core::{
    codecs::{CodecParameters, audio::AudioDecoderOptions},
    errors::Error as SymphoniaError,
    formats::{FormatOptions, FormatReader, TrackType, probe::Hint},
    io::MediaSourceStream,
    meta::MetadataOptions,
};
use thiserror::Error;

/// A single decoded packet of interleaved PCM audio.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioChunk {
    pub sample_rate: u32,
    pub channels: usize,
    pub samples: Vec<f32>,
}

/// Errors encountered while opening or streaming an audio source.
#[derive(Debug, Error)]
pub enum DecodeError {
    #[error("failed to open input: {0}")]
    Io(#[from] std::io::Error),
    #[error("unsupported or invalid media input: {0}")]
    Symphonia(#[from] SymphoniaError),
    #[error("input does not contain a supported audio track")]
    NoAudioTrack,
    #[error("audio track is missing codec parameters")]
    MissingCodecParameters,
    #[error("selected track does not have audio codec parameters")]
    NotAudioCodecParameters,
    #[error("decoded audio has an invalid specification ({sample_rate} Hz, {channels} channels)")]
    InvalidAudioSpec { sample_rate: u32, channels: usize },
}

/// Incrementally decodes one audio track from a media file.
pub struct AudioDecoder {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn symphonia::core::codecs::audio::AudioDecoder>,
    track_id: u32,
    finished: bool,
}

impl AudioDecoder {
    /// Opens a media file and prepares its default audio track for decoding.
    pub fn open(path: &Path) -> Result<Self, DecodeError> {
        let file = File::open(path)?;
        let stream = MediaSourceStream::new(Box::new(file), Default::default());

        let mut hint = Hint::new();
        if let Some(extension) = path.extension().and_then(|extension| extension.to_str()) {
            hint.with_extension(extension);
        }

        let format = symphonia::default::get_probe().probe(
            &hint,
            stream,
            FormatOptions::default(),
            MetadataOptions::default(),
        )?;

        let track = format
            .default_track(TrackType::Audio)
            .ok_or(DecodeError::NoAudioTrack)?;
        let track_id = track.id;
        let codec_parameters = track
            .codec_params
            .as_ref()
            .ok_or(DecodeError::MissingCodecParameters)?;
        let audio_parameters = match codec_parameters {
            CodecParameters::Audio(parameters) => parameters,
            _ => return Err(DecodeError::NotAudioCodecParameters),
        };
        let decoder = symphonia::default::get_codecs()
            .make_audio_decoder(audio_parameters, &AudioDecoderOptions::default())?;

        Ok(Self {
            format,
            decoder,
            track_id,
            finished: false,
        })
    }

    /// Decodes and returns the next non-empty audio packet, or `None` at EOF.
    ///
    /// Only the current decoded packet is copied into owned memory; the full
    /// media file is never accumulated by this decoder.
    pub fn next_chunk(&mut self) -> Result<Option<AudioChunk>, DecodeError> {
        if self.finished {
            return Ok(None);
        }

        loop {
            let packet = match self.format.next_packet()? {
                Some(packet) => packet,
                None => {
                    self.finished = true;
                    return Ok(None);
                }
            };

            if packet.track_id != self.track_id {
                continue;
            }

            let decoded = self.decoder.decode(&packet)?;
            if decoded.is_empty() {
                continue;
            }

            let sample_rate = decoded.spec().rate();
            let channels = decoded.spec().channels().count();
            if sample_rate == 0 || channels == 0 {
                return Err(DecodeError::InvalidAudioSpec {
                    sample_rate,
                    channels,
                });
            }

            let mut samples = Vec::with_capacity(decoded.samples_interleaved());
            decoded.copy_to_vec_interleaved(&mut samples);

            return Ok(Some(AudioChunk {
                sample_rate,
                channels,
                samples,
            }));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        path::{Path, PathBuf},
        sync::atomic::{AtomicU64, Ordering},
    };

    use super::{AudioDecoder, DecodeError};

    static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

    struct TempPath(PathBuf);

    impl TempPath {
        fn new(extension: &str) -> Self {
            let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "osno2-alpha-decoder-{}-{id}.{extension}",
                std::process::id()
            ));
            Self(path)
        }

        fn write(extension: &str, bytes: &[u8]) -> Self {
            let temp = Self::new(extension);
            fs::write(&temp.0, bytes).expect("write temporary media fixture");
            temp
        }

        fn as_path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempPath {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }

    fn pcm_wav(samples: &[i16], channels: u16, sample_rate: u32) -> Vec<u8> {
        assert!(channels > 0);
        assert_eq!(samples.len() % usize::from(channels), 0);

        let bits_per_sample = 16_u16;
        let block_align = channels * (bits_per_sample / 8);
        let byte_rate = sample_rate * u32::from(block_align);
        let data_len = u32::try_from(samples.len() * usize::from(bits_per_sample / 8))
            .expect("fixture data fits in a WAV chunk");
        let riff_len = 36 + data_len;

        let mut wav = Vec::with_capacity(44 + data_len as usize);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&riff_len.to_le_bytes());
        wav.extend_from_slice(b"WAVE");
        wav.extend_from_slice(b"fmt ");
        wav.extend_from_slice(&16_u32.to_le_bytes());
        wav.extend_from_slice(&1_u16.to_le_bytes());
        wav.extend_from_slice(&channels.to_le_bytes());
        wav.extend_from_slice(&sample_rate.to_le_bytes());
        wav.extend_from_slice(&byte_rate.to_le_bytes());
        wav.extend_from_slice(&block_align.to_le_bytes());
        wav.extend_from_slice(&bits_per_sample.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_len.to_le_bytes());
        for sample in samples {
            wav.extend_from_slice(&sample.to_le_bytes());
        }
        wav
    }

    #[test]
    fn streams_generated_stereo_pcm_wav_as_interleaved_f32() {
        let source_samples = [i16::MIN, i16::MAX, 0, 16_384, -16_384, 8_192];
        let fixture = TempPath::write("wav", &pcm_wav(&source_samples, 2, 44_100));
        let mut decoder = AudioDecoder::open(fixture.as_path()).expect("open PCM WAV");

        let mut decoded_samples = Vec::new();
        let mut chunk_count = 0;
        while let Some(chunk) = decoder.next_chunk().expect("decode WAV chunk") {
            assert_eq!(chunk.sample_rate, 44_100);
            assert_eq!(chunk.channels, 2);
            assert!(!chunk.samples.is_empty());
            assert_eq!(chunk.samples.len() % chunk.channels, 0);
            decoded_samples.extend(chunk.samples);
            chunk_count += 1;
        }

        assert!(chunk_count > 0);
        assert_eq!(decoded_samples.len(), source_samples.len());
        let expected = [-1.0, 32_767.0 / 32_768.0, 0.0, 0.5, -0.5, 0.25];
        for (actual, expected) in decoded_samples.iter().zip(expected) {
            assert!((actual - expected).abs() < 0.0001, "{actual} != {expected}");
        }
        assert!(decoder.next_chunk().expect("stable EOF").is_none());
    }

    #[test]
    fn missing_input_returns_an_io_error() {
        let missing = TempPath::new("wav");
        assert!(!missing.as_path().exists());

        assert!(matches!(
            AudioDecoder::open(missing.as_path()),
            Err(DecodeError::Io(_))
        ));
    }

    #[test]
    fn invalid_input_returns_a_decode_error() {
        let invalid = TempPath::write("wav", b"not a valid media file");
        assert!(AudioDecoder::open(invalid.as_path()).is_err());
    }
}
