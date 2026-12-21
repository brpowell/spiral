//! Native WAVE reader: 16, 24 and 32-bit integer PCM and 32-bit float.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use super::error;
use super::pcm_stream::PcmStream;

const WAVE_FORMAT_PCM: u16 = 1;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;

/// Audio read from a WAVE file, at full precision.
pub struct WavAudio {
    pub channels: u16,
    pub sample_rate: u32,
    /// Bit depth of the source: 16, 24 or 32, or the depth an extensible header says
    /// is in use when that is less than the sample's size (such as 24 bits in 32).
    pub bits_per_sample: u32,
    /// Interleaved, full scale at ±1.0. Integer samples up to 24 bits are exact.
    pub samples: Vec<f32>,
}

impl WavAudio {
    /// Rounds to 16 bits for encoders that take nothing deeper. Exact for 16-bit files.
    pub fn into_pcm16(self) -> PcmStream {
        PcmStream {
            channels: self.channels,
            sample_rate: self.sample_rate,
            // `as` saturates, so float samples over full scale clip instead of wrapping.
            samples: self
                .samples
                .into_iter()
                .map(|sample| (sample * 32_768.0).round() as i16)
                .collect(),
        }
    }
}

#[derive(Clone, Copy)]
enum SampleFormat {
    Int16,
    Int24,
    Int32,
    Float32,
}

impl SampleFormat {
    /// `None` when the format is known but its sample size isn't supported.
    fn new(format_tag: u16, bits_per_sample: u16) -> Option<Self> {
        match (format_tag, bits_per_sample) {
            (WAVE_FORMAT_PCM, 16) => Some(Self::Int16),
            (WAVE_FORMAT_PCM, 24) => Some(Self::Int24),
            (WAVE_FORMAT_PCM, 32) => Some(Self::Int32),
            (WAVE_FORMAT_IEEE_FLOAT, 32) => Some(Self::Float32),
            _ => None,
        }
    }

    fn decode(self, bytes: &[u8]) -> Vec<f32> {
        match self {
            Self::Int16 => bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&chunk| f32::from(i16::from_le_bytes(chunk)) / 32_768.0)
                .collect(),
            // In the top three bytes of an i32, so the sign comes along.
            Self::Int24 => bytes
                .as_chunks::<3>()
                .0
                .iter()
                .map(|&[a, b, c]| i32_to_f32(i32::from_le_bytes([0, a, b, c])))
                .collect(),
            Self::Int32 => bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|&chunk| i32_to_f32(i32::from_le_bytes(chunk)))
                .collect(),
            // A stray NaN or infinity would poison every filter downstream.
            Self::Float32 => bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|&chunk| f32::from_le_bytes(chunk))
                .map(|sample| if sample.is_finite() { sample } else { 0.0 })
                .collect(),
        }
    }
}

fn i32_to_f32(sample: i32) -> f32 {
    sample as f32 / 2_147_483_648.0
}

/// The format tag, looking through WAVE_FORMAT_EXTENSIBLE to its subformat.
fn resolve_format_tag(format_tag: u16, fmt_body: &[u8]) -> Option<u16> {
    let tag = if format_tag == WAVE_FORMAT_EXTENSIBLE {
        let subformat = fmt_body.get(24..28)?;
        u16::try_from(u32::from_le_bytes(subformat.try_into().ok()?)).ok()?
    } else {
        format_tag
    };
    matches!(tag, WAVE_FORMAT_PCM | WAVE_FORMAT_IEEE_FLOAT).then_some(tag)
}

/// Bits in use per sample: an extensible header can declare fewer than the sample's size.
fn source_depth(format_tag: u16, fmt_body: &[u8], bits_per_sample: u16) -> u32 {
    let valid_bits = (format_tag == WAVE_FORMAT_EXTENSIBLE)
        .then(|| fmt_body.get(18..20))
        .flatten()
        .map(|bytes| u16::from_le_bytes([bytes[0], bytes[1]]))
        .filter(|bits| (16..=bits_per_sample).contains(bits));
    u32::from(valid_bits.unwrap_or(bits_per_sample))
}

pub fn read_pcm_from_wav(path: &Path) -> Result<WavAudio, String> {
    let label = error::file_label(path);
    let mut file = File::open(path).map_err(|err| format!("Failed to open {label}: {err}"))?;
    let mut data = Vec::new();
    file.read_to_end(&mut data)
        .map_err(|err| error::format_wav_read_failure(path, &err.to_string()))?;

    if data.len() < 44 || &data[0..4] != b"RIFF" || &data[8..12] != b"WAVE" {
        return Err(error::format_wav_read_failure(path, "not a WAVE file"));
    }

    let mut offset = 12;
    let mut audio_format = None;
    let mut fmt_body = None;
    let mut channels = None;
    let mut sample_rate = None;
    let mut block_align = None;
    let mut bits_per_sample = None;
    let mut data_offset = None;
    let mut data_size = None;

    while offset + 8 <= data.len() {
        let chunk_id = &data[offset..offset + 4];
        let chunk_size = u32::from_le_bytes([
            data[offset + 4],
            data[offset + 5],
            data[offset + 6],
            data[offset + 7],
        ]) as usize;
        offset += 8;

        if offset + chunk_size > data.len() {
            break;
        }

        if chunk_id == b"fmt " && chunk_size >= 16 {
            let body = &data[offset..offset + chunk_size];
            audio_format = Some(u16::from_le_bytes([body[0], body[1]]));
            fmt_body = Some(body);
            channels = Some(u16::from_le_bytes([body[2], body[3]]));
            sample_rate = Some(u32::from_le_bytes([body[4], body[5], body[6], body[7]]));
            block_align = Some(u16::from_le_bytes([body[12], body[13]]));
            bits_per_sample = Some(u16::from_le_bytes([body[14], body[15]]));
        } else if chunk_id == b"data" {
            data_offset = Some(offset);
            data_size = Some(chunk_size);
        }

        offset += chunk_size + (chunk_size % 2);
    }

    let audio_format =
        audio_format.ok_or_else(|| error::format_wav_read_failure(path, "missing fmt chunk"))?;
    let fmt_body =
        fmt_body.ok_or_else(|| error::format_wav_read_failure(path, "missing fmt chunk"))?;
    let format_tag = resolve_format_tag(audio_format, fmt_body)
        .ok_or_else(|| error::format_wav_read_failure(path, "only PCM WAVE files are supported"))?;

    let channels =
        channels.ok_or_else(|| error::format_wav_read_failure(path, "missing channel count"))?;
    let sample_rate =
        sample_rate.ok_or_else(|| error::format_wav_read_failure(path, "missing sample rate"))?;
    let bits_per_sample = bits_per_sample.unwrap_or(16);
    let sample_format = SampleFormat::new(format_tag, bits_per_sample).ok_or_else(|| {
        error::format_wav_read_failure(
            path,
            &format!("unsupported sample size: {bits_per_sample}-bit"),
        )
    })?;

    // Padded samples (24 bits in 4 bytes) would read as noise, and a plain header doesn't
    // say which end the padding is on. 16-bit files with a wrong block size play fine, so
    // the field isn't enforced there.
    let expected_block = u32::from(channels) * u32::from(bits_per_sample / 8);
    let block_align = block_align.map_or(0, u32::from);
    if bits_per_sample != 16 && block_align != expected_block {
        return Err(error::format_wav_read_failure(
            path,
            &format!(
                "unsupported block size: {block_align} bytes for {channels} channels \
                 at {bits_per_sample}-bit"
            ),
        ));
    }

    let data_offset =
        data_offset.ok_or_else(|| error::format_wav_read_failure(path, "missing data chunk"))?;
    let data_size = data_size.unwrap_or(0);
    if data_size == 0 || data_offset + data_size > data.len() {
        return Err(error::format_wav_read_failure(path, "empty audio data"));
    }

    let samples = sample_format.decode(&data[data_offset..data_offset + data_size]);
    if samples.is_empty() {
        return Err(error::format_wav_read_failure(path, "no audio samples"));
    }

    Ok(WavAudio {
        channels,
        sample_rate,
        bits_per_sample: source_depth(audio_format, fmt_body, bits_per_sample),
        samples,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_fixtures::wav::{encode_samples, WavSpec};

    /// Full scale, both signs, and values only a deeper format can hold.
    const VALUES: [f64; 8] = [
        0.0,
        0.5,
        -0.5,
        -1.0,
        100.0 / 32_768.0,
        -100.0 / 32_768.0,
        1.0 / 8_388_608.0,
        -3.0 / 8_388_608.0,
    ];

    fn read(spec: WavSpec, data: &[u8]) -> Result<WavAudio, String> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.wav");
        spec.write(&path, data);
        read_pcm_from_wav(&path)
    }

    #[test]
    fn reads_every_depth_plain_and_extensible_mono_and_stereo() {
        for (float, bits) in [(false, 16), (false, 24), (false, 32), (true, 32)] {
            for channels in [1, 2] {
                for extensible in [false, true] {
                    let spec = WavSpec {
                        float,
                        extensible,
                        ..WavSpec::pcm(bits, channels, 44_100)
                    };
                    let wav = read(spec, &encode_samples(&spec, &VALUES)).unwrap();
                    assert_eq!(wav.channels, channels, "{spec:?}");
                    assert_eq!(wav.sample_rate, 44_100, "{spec:?}");
                    assert_eq!(wav.bits_per_sample, u32::from(bits), "{spec:?}");
                    let expected: Vec<f32> = VALUES
                        .iter()
                        .map(|value| match bits {
                            16 => ((value * 32_768.0).round() / 32_768.0) as f32,
                            _ => *value as f32,
                        })
                        .collect();
                    assert_eq!(wav.samples, expected, "{spec:?}");
                }
            }
        }
    }

    #[test]
    fn every_16_bit_value_survives_the_round_trip() {
        let samples: Vec<i16> = (i16::MIN..=i16::MAX).collect();
        let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let pcm = read(WavSpec::pcm(16, 2, 44_100), &data)
            .unwrap()
            .into_pcm16();
        assert_eq!(pcm.samples, samples);
    }

    #[test]
    fn reports_the_valid_bits_of_an_extensible_header() {
        let spec = WavSpec {
            extensible: true,
            valid_bits: 24,
            ..WavSpec::pcm(32, 2, 96_000)
        };
        let wav = read(spec, &encode_samples(&spec, &VALUES)).unwrap();
        assert_eq!(wav.bits_per_sample, 24);
        assert_eq!(wav.samples[1], 0.5);

        // Nonsense in the field falls back to the sample size.
        let spec = WavSpec {
            valid_bits: 0,
            ..spec
        };
        let wav = read(spec, &encode_samples(&spec, &VALUES)).unwrap();
        assert_eq!(wav.bits_per_sample, 32);
    }

    #[test]
    fn float_over_full_scale_is_kept_and_clips_at_16_bits() {
        let spec = WavSpec {
            float: true,
            ..WavSpec::pcm(32, 1, 44_100)
        };
        let data: Vec<u8> = [1.5f32, -1.5, f32::NAN, f32::INFINITY]
            .iter()
            .flat_map(|s| s.to_le_bytes())
            .collect();
        let wav = read(spec, &data).unwrap();
        assert_eq!(wav.samples, [1.5, -1.5, 0.0, 0.0]);
        assert_eq!(wav.into_pcm16().samples, [i16::MAX, i16::MIN, 0, 0]);
    }

    #[test]
    fn rejects_deep_samples_padded_to_a_larger_block() {
        // 24-bit samples in 4-byte slots: read three bytes at a time, this is noise.
        let spec = WavSpec {
            block_align: 8,
            ..WavSpec::pcm(24, 2, 44_100)
        };
        let err = read(spec, &[0, 0, 0, 64].repeat(8)).err().unwrap();
        assert!(err.contains("unsupported block size: 8 bytes"), "{err}");
    }

    #[test]
    fn a_wrong_block_size_does_not_stop_a_16_bit_file() {
        let spec = WavSpec {
            block_align: 0,
            ..WavSpec::pcm(16, 2, 44_100)
        };
        let wav = read(spec, &encode_samples(&spec, &[0.5, -0.5])).unwrap();
        assert_eq!(wav.samples, [0.5, -0.5]);
    }

    #[test]
    fn rejects_unsupported_sample_sizes() {
        let err = read(WavSpec::pcm(8, 1, 44_100), &[128; 8]).err().unwrap();
        assert!(err.contains("unsupported sample size: 8-bit"), "{err}");
    }
}
