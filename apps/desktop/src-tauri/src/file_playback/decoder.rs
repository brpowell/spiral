//! Incremental Symphonia / opus-decoder source for file PCM playback.
//!
//! Supported library codecs: OGG Vorbis, Opus, ALAC, AAC, MP3, FLAC, and PCM/WAV.
//! Opus uses `opus-decoder`; most formats use Symphonia. WAVE uses a native
//! RIFF reader so ID3-tagged files Spiral writes still play.
//!
//! Gapless: Symphonia opens with `enable_gapless` so MP3/Vorbis apply packet
//! trim; the Opus backend honors `packet.trim_*`; AAC uses `iTunSMPB` when
//! present (see `itunes_smpb`).

use std::collections::VecDeque;
use std::fs::File;
use std::path::Path;

use opus_decoder::OpusDecoder;
use symphonia::core::audio::{AudioBufferRef, SampleBuffer};
use symphonia::core::codecs::{
    Decoder, DecoderOptions, CODEC_TYPE_AAC, CODEC_TYPE_NULL, CODEC_TYPE_OPUS,
};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::{FormatOptions, FormatReader, Packet, SeekMode, SeekTo};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;

use super::intact::Tally;
use crate::itunes_smpb;

const OPUS_PCM_BUFFER_SAMPLES: usize = 5760 * 2;
/// Symphonia often rejects Accurate seeks at exact EOS; leave a small margin.
const SEEK_END_MARGIN_SECONDS: f64 = 0.05;
const SEEK_BACKOFF_STEP_SECONDS: f64 = 0.25;

/// AAC-only sample trim driven by `iTunSMPB` (Symphonia does not packet-trim AAC).
#[derive(Debug)]
struct AacPrimingTrim {
    delay_frames: u32,
    channels: u32,
    /// Interleaved samples still to discard from the start.
    remaining_skip: u64,
    /// Max interleaved content samples to emit after leading skip (from original frame count).
    max_content_samples: Option<u64>,
    content_samples_emitted: u64,
}

enum Backend {
    Symphonia {
        format: Box<dyn FormatReader>,
        track_id: u32,
        decoder: Box<dyn Decoder>,
        channels: usize,
        sample_rate: u32,
        pending: VecDeque<f32>,
    },
    Opus {
        format: Box<dyn FormatReader>,
        track_id: u32,
        decoder: Box<OpusDecoder>,
        channels: usize,
        sample_rate: u32,
        pending: VecDeque<f32>,
        pcm_scratch: Vec<f32>,
        /// Frames of encoder run-up at the start, which Symphonia only states for Ogg.
        pre_skip: u64,
    },
    /// Interleaved f32 from the native WAVE reader (ID3-safe).
    PcmBuffer {
        samples: Vec<f32>,
        position: usize,
        channels: usize,
        sample_rate: u32,
    },
}

pub struct StreamingDecoder {
    backend: Backend,
    duration_seconds: f64,
    samples_emitted: u64,
    /// Set for AAC when `iTunSMPB` is present; unused for MP3/Vorbis (packet trim).
    aac_trim: Option<AacPrimingTrim>,
    /// Why the stream ended early: reading the file failed (see
    /// [`StreamingDecoder::take_read_error`]), as opposed to reaching its end.
    read_error: Option<String>,
    /// Bit depth of the source's PCM, or `None` for lossy codecs, whose decoded
    /// samples have no fixed depth. See [`StreamingDecoder::source_bits_per_sample`].
    source_bits_per_sample: Option<u32>,
    /// What came out so far, for [`open_whole`](Self::open_whole). `None` for WAV, which doesn't
    /// open unless it's all there.
    tally: Option<Tally>,
}

impl StreamingDecoder {
    pub fn open(path: &Path) -> Result<Self, String> {
        Self::open_with(path, true, false)
    }

    /// For a file that has to be all there: ask [`damage`](Self::damage) at its end. Never ends at
    /// a length that's only a guess, as an MP3 without a length header can be longer than
    /// Symphonia thinks.
    pub fn open_whole(path: &Path) -> Result<Self, String> {
        let source = Self::open_with(path, true, true)?;
        if source.tally.as_ref().is_some_and(Tally::length_is_guessed) {
            return Self::open_with(path, false, true);
        }
        Ok(source)
    }

    fn open_with(path: &Path, gapless: bool, tallied: bool) -> Result<Self, String> {
        if path
            .extension()
            .and_then(|value| value.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("wav"))
        {
            return Self::open_wav(path);
        }

        Self::open_symphonia(path, gapless, tallied)
    }

    fn open_wav(path: &Path) -> Result<Self, String> {
        let label = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("audio");

        let pcm = crate::transcoder::read_pcm_from_wav(path)
            .map_err(|err| format!("Failed to open {label}: {err}"))?;
        let channels = (pcm.channels as usize).clamp(1, 2);
        let sample_rate = pcm.sample_rate;
        if sample_rate == 0 {
            return Err(format!("Missing sample rate in {label}"));
        }

        let source_channels = usize::from(pcm.channels.max(1));
        let frames = pcm.samples.len() / source_channels;
        let duration_seconds = frames as f64 / f64::from(sample_rate);
        let samples = if source_channels > channels {
            // Multichannel plays its front left and right, like the other formats.
            pcm.samples
                .chunks_exact(source_channels)
                .flat_map(|frame| [frame[0], frame[1]])
                .collect()
        } else {
            pcm.samples
        };

        Ok(Self {
            backend: Backend::PcmBuffer {
                samples,
                position: 0,
                channels,
                sample_rate,
            },
            duration_seconds,
            samples_emitted: 0,
            aac_trim: None,
            read_error: None,
            source_bits_per_sample: Some(pcm.bits_per_sample),
            tally: None,
        })
    }

    fn open_symphonia(path: &Path, gapless: bool, tallied: bool) -> Result<Self, String> {
        let label = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("audio");

        let file = File::open(path).map_err(|err| {
            if crate::fs_probe::is_network_failure(&err) {
                format!("{}: {label}: {err}", crate::sources::SOURCE_UNAVAILABLE)
            } else {
                format!("Failed to open {label}: {err}")
            }
        })?;
        let mss = MediaSourceStream::new(Box::new(file), Default::default());

        let mut hint = Hint::new();
        if let Some(ext) = path.extension().and_then(|value| value.to_str()) {
            hint.with_extension(ext);
        }

        let probed = symphonia::default::get_probe()
            .format(
                &hint,
                mss,
                &FormatOptions {
                    enable_gapless: gapless,
                    ..Default::default()
                },
                &MetadataOptions::default(),
            )
            .map_err(|err| format_open_failure(label, err))?;

        let format = probed.format;
        let track = format
            .tracks()
            .iter()
            .find(|track| track.codec_params.codec != CODEC_TYPE_NULL)
            .ok_or_else(|| format!("No decodable audio track in {label}"))?;

        let track_id = track.id;
        let codec = track.codec_params.codec;
        let n_frames = track.codec_params.n_frames;
        let sample_rate = track
            .codec_params
            .sample_rate
            .filter(|rate| *rate > 0)
            .ok_or_else(|| format!("Missing sample rate in {label}"))?;

        let mut duration_seconds = n_frames
            .zip(track.codec_params.sample_rate)
            .map(|(frames, rate)| frames as f64 / f64::from(rate))
            .filter(|seconds| *seconds > 0.0)
            .unwrap_or(0.0);

        let smpb = if codec == CODEC_TYPE_AAC {
            itunes_smpb::read_itunes_smpb(path)
        } else {
            None
        };

        let source_bits_per_sample = if is_lossy_codec(codec) {
            None
        } else {
            track.codec_params.bits_per_sample
        };
        let ticks_per_second = track
            .codec_params
            .time_base
            .map_or(f64::from(sample_rate), |base| {
                f64::from(base.denom) / f64::from(base.numer)
            });
        let tally = tallied.then(|| {
            Tally::new(
                path,
                codec,
                ticks_per_second,
                !is_lossy_codec(codec),
                n_frames,
            )
        });
        let codec_params = track.codec_params.clone();
        let channel_layout = track.codec_params.channels;

        let backend = if codec == CODEC_TYPE_OPUS {
            let channels = channel_layout
                .map(|layout| layout.count())
                .filter(|count| *count > 0)
                .unwrap_or(2)
                .min(2);

            // opus-decoder output rate; Opus packets decode to 48 kHz PCM.
            let decoder = Box::new(
                OpusDecoder::new(48_000, channels)
                    .map_err(|err| format!("Failed to init Opus decoder for {label}: {err}"))?,
            );

            Backend::Opus {
                format,
                track_id,
                decoder,
                channels,
                sample_rate: 48_000,
                pending: VecDeque::new(),
                pcm_scratch: vec![0.0; OPUS_PCM_BUFFER_SAMPLES],
                pre_skip: u64::from(codec_params.delay.unwrap_or(0)),
            }
        } else {
            let decoder = symphonia::default::get_codecs()
                .make(&codec_params, &DecoderOptions::default())
                .map_err(|err| format!("Unsupported codec {codec:?} in {label}: {err}"))?;

            let channels = output_channels_for_track(channel_layout)?;

            Backend::Symphonia {
                format,
                track_id,
                decoder,
                channels,
                sample_rate,
                pending: VecDeque::new(),
            }
        };

        let channels = match &backend {
            Backend::Symphonia { channels, .. }
            | Backend::Opus { channels, .. }
            | Backend::PcmBuffer { channels, .. } => *channels as u32,
        };

        let aac_trim = smpb.map(|smpb| {
            if let Some(original) = smpb.original_frames {
                if sample_rate > 0 {
                    duration_seconds = original as f64 / f64::from(sample_rate);
                }
            } else if let Some(total) = n_frames {
                let trimmed = total
                    .saturating_sub(u64::from(smpb.delay_frames))
                    .saturating_sub(u64::from(smpb.padding_frames));
                if sample_rate > 0 && trimmed > 0 {
                    duration_seconds = trimmed as f64 / f64::from(sample_rate);
                }
            }
            AacPrimingTrim {
                delay_frames: smpb.delay_frames,
                channels,
                remaining_skip: u64::from(smpb.delay_frames) * u64::from(channels),
                max_content_samples: smpb
                    .original_frames
                    .map(|frames| frames.saturating_mul(u64::from(channels))),
                content_samples_emitted: 0,
            }
        });

        Ok(Self {
            backend,
            duration_seconds,
            samples_emitted: 0,
            aac_trim,
            read_error: None,
            source_bits_per_sample,
            tally,
        })
    }

    pub fn duration_seconds(&self) -> f64 {
        self.duration_seconds
    }

    pub fn sample_rate(&self) -> u32 {
        match &self.backend {
            Backend::Symphonia { sample_rate, .. }
            | Backend::Opus { sample_rate, .. }
            | Backend::PcmBuffer { sample_rate, .. } => *sample_rate,
        }
    }

    pub fn channels(&self) -> u16 {
        match &self.backend {
            Backend::Symphonia { channels, .. }
            | Backend::Opus { channels, .. }
            | Backend::PcmBuffer { channels, .. } => *channels as u16,
        }
    }

    /// Bit depth of the source's PCM (FLAC, ALAC, WAV and other PCM), or `None`
    /// for lossy codecs. A 16-bit (or shallower) source at 44.1 kHz converts to CD audio
    /// bit for bit; anything else needs requantizing.
    pub fn source_bits_per_sample(&self) -> Option<u32> {
        self.source_bits_per_sample
    }

    pub fn position_seconds(&self) -> f64 {
        let rate = self.sample_rate();
        let channels = self.channels().max(1) as u64;
        if rate == 0 {
            return 0.0;
        }
        (self.samples_emitted / channels) as f64 / f64::from(rate)
    }

    pub fn seek_seconds(&mut self, seconds: f64) -> Result<(), String> {
        if let Backend::PcmBuffer {
            samples,
            position,
            channels,
            sample_rate,
        } = &mut self.backend
        {
            let channels = (*channels).max(1);
            let frame = (seconds.max(0.0) * f64::from(*sample_rate)).round() as usize;
            let max_frame = samples.len() / channels;
            *position = frame.min(max_frame) * channels;
            self.samples_emitted = *position as u64;
            return Ok(());
        }

        // Symphonia Accurate seek to exact EOS (or past the last packet) often
        // fails with "end of stream". Clamp slightly before duration and fall
        // back through Coarse + backed-off targets so scrub/crossfade seeks
        // near the end still land.
        let mut target = seconds.max(0.0);
        if self.duration_seconds > 0.0 {
            let max_seek = (self.duration_seconds - SEEK_END_MARGIN_SECONDS).max(0.0);
            target = target.min(max_seek);
        }

        if self.try_format_seek(target, SeekMode::Accurate).is_ok() {
            self.rearm_aac_trim_after_seek(seconds);
            return Ok(());
        }
        if self.try_format_seek(target, SeekMode::Coarse).is_ok() {
            self.rearm_aac_trim_after_seek(seconds);
            return Ok(());
        }

        let mut backoff = target;
        for _ in 0..8 {
            if backoff <= 0.0 {
                break;
            }
            backoff = (backoff - SEEK_BACKOFF_STEP_SECONDS).max(0.0);
            if self.try_format_seek(backoff, SeekMode::Coarse).is_ok() {
                self.rearm_aac_trim_after_seek(seconds);
                return Ok(());
            }
        }

        self.try_format_seek(0.0, SeekMode::Coarse)
            .map_err(|err| format!("Seek failed: {err}"))?;
        self.rearm_aac_trim_after_seek(0.0);
        Ok(())
    }

    fn rearm_aac_trim_after_seek(&mut self, requested_seconds: f64) {
        let sample_rate = self.sample_rate();
        let Some(trim) = self.aac_trim.as_mut() else {
            return;
        };
        if requested_seconds <= SEEK_END_MARGIN_SECONDS {
            trim.remaining_skip = u64::from(trim.delay_frames) * u64::from(trim.channels);
            trim.content_samples_emitted = 0;
        } else {
            trim.remaining_skip = 0;
            let frame = (requested_seconds.max(0.0) * f64::from(sample_rate)).round() as u64;
            trim.content_samples_emitted = frame.saturating_mul(u64::from(trim.channels));
        }
    }

    fn try_format_seek(&mut self, seconds: f64, mode: SeekMode) -> Result<(), String> {
        let track_id = match &self.backend {
            Backend::Symphonia { track_id, .. } | Backend::Opus { track_id, .. } => *track_id,
            Backend::PcmBuffer { .. } => return Ok(()),
        };

        let time = Time::from(seconds.max(0.0));
        let seeked_to = match &mut self.backend {
            Backend::Symphonia { format, .. } | Backend::Opus { format, .. } => format
                .seek(
                    mode,
                    SeekTo::Time {
                        time,
                        track_id: Some(track_id),
                    },
                )
                .map_err(|err| err.to_string())?,
            Backend::PcmBuffer { .. } => return Ok(()),
        };

        self.samples_emitted = seeked_to
            .actual_ts
            .saturating_mul(u64::from(self.channels()));

        clear_pending(&mut self.backend);

        let sample_rate = self.sample_rate();
        let channels = self.channels() as usize;

        match &mut self.backend {
            Backend::Symphonia { decoder, .. } => decoder.reset(),
            Backend::Opus { decoder, .. } => {
                **decoder = OpusDecoder::new(sample_rate, channels)
                    .map_err(|err| format!("Failed to reset Opus decoder: {err}"))?;
            }
            Backend::PcmBuffer { .. } => {}
        }

        Ok(())
    }

    fn aac_content_exhausted(&self) -> bool {
        self.aac_trim.as_ref().is_some_and(|trim| {
            trim.remaining_skip == 0
                && trim
                    .max_content_samples
                    .is_some_and(|max| trim.content_samples_emitted >= max)
        })
    }

    /// Returns `Some(sample)` when the sample should be emitted, `None` when discarded.
    fn apply_aac_trim_sample(&mut self, sample: f32) -> Option<f32> {
        let Some(trim) = self.aac_trim.as_mut() else {
            return Some(sample);
        };

        if trim.remaining_skip > 0 {
            trim.remaining_skip -= 1;
            return None;
        }

        if let Some(max) = trim.max_content_samples {
            if trim.content_samples_emitted >= max {
                return None;
            }
            trim.content_samples_emitted += 1;
        }

        Some(sample)
    }

    /// Why the stream ended early, if reading the file failed rather than it
    /// reaching its end. Taken once.
    pub fn take_read_error(&mut self) -> Option<String> {
        self.read_error.take()
    }

    /// What's missing from a file that was opened with [`open_whole`](Self::open_whole) and has
    /// been decoded to its end, if anything: see [`intact`](super::intact). `recorded_seconds` is how long the library says it is.
    pub fn damage(&self, recorded_seconds: Option<f64>) -> Option<String> {
        self.tally
            .as_ref()?
            .damage(self.aac_content_exhausted(), recorded_seconds)
    }

    pub fn next_sample(&mut self) -> Option<f32> {
        if self.aac_content_exhausted() {
            return None;
        }

        if let Backend::PcmBuffer {
            samples, position, ..
        } = &mut self.backend
        {
            if *position >= samples.len() {
                return None;
            }
            let sample = samples[*position];
            *position += 1;
            self.samples_emitted += 1;
            return Some(sample);
        }

        loop {
            if self.aac_content_exhausted() {
                clear_pending(&mut self.backend);
                return None;
            }

            if let Some(sample) = pop_pending(&mut self.backend) {
                if let Some(trimmed) = self.apply_aac_trim_sample(sample) {
                    self.samples_emitted += 1;
                    return Some(trimmed);
                }
                continue;
            }

            match self.decode_more() {
                Ok(true) => {}
                Ok(false) => return None,
                Err(err) => {
                    eprintln!("file decode error: {err}");
                    self.read_error = Some(err);
                    return None;
                }
            }
        }
    }

    fn decode_more(&mut self) -> Result<bool, String> {
        let tally = std::cell::RefCell::new(self.tally.as_mut());
        let count = |packet: &Packet, decoded| {
            if let Some(tally) = tally.borrow_mut().as_mut() {
                tally.packet(packet, decoded);
            }
        };
        let broke_off = |why: &SymphoniaError| {
            if let Some(tally) = tally.borrow_mut().as_mut() {
                tally.broke_off(why);
            }
        };
        match &mut self.backend {
            Backend::PcmBuffer { .. } => Ok(false),
            Backend::Symphonia {
                format,
                track_id,
                decoder,
                channels,
                pending,
                ..
            } => loop {
                let packet = match format.next_packet() {
                    Ok(packet) => packet,
                    Err(SymphoniaError::IoError(err))
                        if err.kind() == std::io::ErrorKind::UnexpectedEof =>
                    {
                        return Ok(false);
                    }
                    Err(SymphoniaError::IoError(err)) => return Err(read_failure(&err)),
                    Err(SymphoniaError::ResetRequired) => {
                        decoder.reset();
                        continue;
                    }
                    Err(err) => {
                        broke_off(&err);
                        return Ok(false);
                    }
                };

                if packet.track_id() != *track_id {
                    continue;
                }

                let decoded = match decoder.decode(&packet) {
                    Ok(decoded) => decoded,
                    Err(SymphoniaError::DecodeError(_)) => {
                        count(&packet, false);
                        continue;
                    }
                    Err(SymphoniaError::ResetRequired) => {
                        decoder.reset();
                        count(&packet, false);
                        continue;
                    }
                    Err(err) => {
                        broke_off(&err);
                        return Ok(false);
                    }
                };
                count(&packet, true);

                append_decoded(decoded, *channels, pending);
                if !pending.is_empty() {
                    return Ok(true);
                }
            },
            Backend::Opus {
                format,
                track_id,
                decoder,
                channels,
                pending,
                pcm_scratch,
                pre_skip,
                ..
            } => loop {
                let packet = match format.next_packet() {
                    Ok(packet) => packet,
                    Err(SymphoniaError::IoError(err))
                        if err.kind() == std::io::ErrorKind::UnexpectedEof =>
                    {
                        return Ok(false);
                    }
                    Err(SymphoniaError::IoError(err)) => return Err(read_failure(&err)),
                    Err(err) => {
                        broke_off(&err);
                        return Ok(false);
                    }
                };

                if packet.track_id() != *track_id {
                    continue;
                }

                if packet.trim_start() > 0 {
                    // It does the trimming itself.
                    *pre_skip = 0;
                }
                // By position, so that it also holds after a seek.
                let run_up = pre_skip.saturating_sub(packet.ts());
                let trim_start = (packet.trim_start() as usize).max(run_up as usize);
                let trim_end = packet.trim_end() as usize;

                let frame_samples = match decoder.decode_float(packet.buf(), pcm_scratch, false) {
                    Ok(samples) => samples,
                    Err(_) => {
                        count(&packet, false);
                        continue;
                    }
                };
                count(&packet, true);

                if frame_samples == 0 {
                    continue;
                }

                let channels = *channels;
                let start = trim_start.min(frame_samples) * channels;
                let end_trim = trim_end.min(frame_samples.saturating_sub(trim_start)) * channels;
                let interleaved = frame_samples * channels;
                let end = interleaved.saturating_sub(end_trim).max(start);

                for sample in pcm_scratch[start..end].iter() {
                    pending.push_back(*sample);
                }

                if !pending.is_empty() {
                    return Ok(true);
                }
            },
        }
    }
}

fn clear_pending(backend: &mut Backend) {
    match backend {
        Backend::Symphonia { pending, .. } | Backend::Opus { pending, .. } => pending.clear(),
        Backend::PcmBuffer { .. } => {}
    }
}

fn pop_pending(backend: &mut Backend) -> Option<f32> {
    match backend {
        Backend::Symphonia { pending, .. } | Backend::Opus { pending, .. } => pending.pop_front(),
        Backend::PcmBuffer { .. } => None,
    }
}

fn is_lossy_codec(codec: symphonia::core::codecs::CodecType) -> bool {
    use symphonia::core::codecs::{
        CODEC_TYPE_MP1, CODEC_TYPE_MP2, CODEC_TYPE_MP3, CODEC_TYPE_VORBIS,
    };
    [
        CODEC_TYPE_AAC,
        CODEC_TYPE_MP1,
        CODEC_TYPE_MP2,
        CODEC_TYPE_MP3,
        CODEC_TYPE_OPUS,
        CODEC_TYPE_VORBIS,
    ]
    .contains(&codec)
}

fn output_channels_for_track(
    channels: Option<symphonia::core::audio::Channels>,
) -> Result<usize, String> {
    let count = channels
        .map(|layout| layout.count())
        .filter(|count| *count > 0)
        .unwrap_or(2);
    Ok(count.clamp(1, 2))
}

fn append_decoded(
    decoded: AudioBufferRef<'_>,
    output_channels: usize,
    pending: &mut VecDeque<f32>,
) {
    let spec = *decoded.spec();
    let duration = decoded.capacity() as u64;
    let mut sample_buf = SampleBuffer::<f32>::new(duration, spec);
    sample_buf.copy_interleaved_ref(decoded);
    let samples = sample_buf.samples();
    let source_channels = spec.channels.count();

    if source_channels <= 1 {
        for &sample in samples {
            for _ in 0..output_channels {
                pending.push_back(sample);
            }
        }
        return;
    }

    if source_channels == 2 || output_channels == 1 {
        if output_channels == 1 {
            for chunk in samples.chunks(source_channels) {
                let left = chunk.first().copied().unwrap_or(0.0);
                let right = chunk.get(1).copied().unwrap_or(left);
                pending.push_back((left + right) * 0.5);
            }
        } else {
            for chunk in samples.chunks(source_channels) {
                pending.push_back(chunk.first().copied().unwrap_or(0.0));
                pending.push_back(chunk.get(1).copied().unwrap_or(0.0));
            }
        }
        return;
    }

    // Downmix multichannel to stereo.
    for chunk in samples.chunks(source_channels) {
        let left = chunk.first().copied().unwrap_or(0.0);
        let right = chunk.get(1).copied().unwrap_or(left);
        pending.push_back(left);
        pending.push_back(right);
    }
}

/// A read that failed partway through: `source_unavailable` when the file's
/// folder stopped answering (a dropped network share).
fn read_failure(err: &std::io::Error) -> String {
    if crate::fs_probe::is_network_failure(err) {
        format!("{}: {err}", crate::sources::SOURCE_UNAVAILABLE)
    } else {
        format!("read failed: {err}")
    }
}

fn format_open_failure(label: &str, err: SymphoniaError) -> String {
    format!("Could not open {label}: {err}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_fixtures::wav::{encode_samples, WavSpec};
    use crate::test_fixtures::{m4a, wav};

    #[test]
    fn streaming_decoder_plays_wavs_at_their_own_depth() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("deep.wav");
        // The last two vanish in 16 bits.
        let values = [0.25, -0.75, 1.0 / 8_388_608.0, -3.0 / 8_388_608.0];
        for (float, bits) in [(false, 16), (false, 24), (false, 32), (true, 32)] {
            for channels in [1, 2] {
                let spec = WavSpec {
                    float,
                    ..WavSpec::pcm(bits, channels, 44_100)
                };
                spec.write(&path, &encode_samples(&spec, &values));

                let mut source = StreamingDecoder::open(&path).unwrap();
                assert_eq!(source.source_bits_per_sample(), Some(u32::from(bits)));
                assert_eq!(source.channels(), channels);
                let expected = match bits {
                    16 => [0.25, -0.75, 0.0, 0.0],
                    _ => values.map(|value| value as f32),
                };
                let samples: Vec<f32> = std::iter::from_fn(|| source.next_sample()).collect();
                assert_eq!(samples, expected, "{spec:?}");

                source.seek_seconds(0.0).unwrap();
                assert_eq!(source.next_sample(), Some(0.25));
            }
        }
    }

    #[test]
    fn streaming_decoder_plays_the_front_pair_of_a_multichannel_wav() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("surround.wav");
        let spec = WavSpec {
            extensible: true,
            ..WavSpec::pcm(24, 6, 48_000)
        };
        let frame = [0.5, -0.5, 0.1, 0.1, 0.1, 0.1];
        spec.write(&path, &encode_samples(&spec, &frame.repeat(2)));

        let mut source = StreamingDecoder::open(&path).unwrap();
        assert_eq!(source.channels(), 2);
        let samples: Vec<f32> = std::iter::from_fn(|| source.next_sample()).collect();
        assert_eq!(samples, [0.5, -0.5, 0.5, -0.5]);
    }

    #[test]
    fn a_read_that_times_out_says_the_folder_is_unavailable() {
        let timed_out = std::io::Error::from(std::io::ErrorKind::TimedOut);
        assert!(read_failure(&timed_out).starts_with(crate::sources::SOURCE_UNAVAILABLE));
        let bad = std::io::Error::from(std::io::ErrorKind::InvalidData);
        assert!(read_failure(&bad).starts_with("read failed"));
    }

    #[test]
    fn output_channels_caps_at_stereo() {
        assert_eq!(
            output_channels_for_track(Some(symphonia::core::audio::Channels::FRONT_LEFT)).unwrap(),
            1
        );
    }

    #[test]
    fn streaming_decoder_opens_aac_m4a_fixture() {
        let mut source =
            StreamingDecoder::open(&m4a::moov_before_mdat_fixture_path()).expect("open aac m4a");
        assert!(source.sample_rate() > 0);
        assert!(source.next_sample().is_some());
    }

    #[test]
    fn streaming_decoder_opens_flac_fixture() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/minimal.flac");
        let mut source = StreamingDecoder::open(&path).expect("open flac");
        assert!(source.sample_rate() > 0);
        assert!(source.next_sample().is_some());
    }

    #[test]
    fn streaming_decoder_opens_wav_fixture() {
        let mut source = StreamingDecoder::open(&wav::tagged_fixture_path()).expect("open wav");
        assert_eq!(source.sample_rate(), 48_000);
        assert!(source.next_sample().is_some());
    }

    #[test]
    fn streaming_decoder_seek_to_duration_does_not_fail() {
        // Seeking to exact duration historically failed with Symphonia "end of stream".
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/minimal.ogg");
        let mut source = StreamingDecoder::open(&path).expect("open ogg");
        let duration = source.duration_seconds();
        assert!(duration > 0.0);
        source
            .seek_seconds(duration)
            .expect("seek to duration should succeed");
        source
            .seek_seconds(duration + 1.0)
            .expect("seek past duration should clamp");
    }

    #[test]
    fn streaming_decoder_seek_near_end_can_continue_decoding() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/minimal.ogg");
        let mut source = StreamingDecoder::open(&path).expect("open ogg");
        let duration = source.duration_seconds();
        source
            .seek_seconds((duration - 0.5).max(0.0))
            .expect("seek near end");
        assert!(source.next_sample().is_some());
    }

    #[test]
    fn streaming_decoder_applies_opus_packet_trim() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/minimal.opus");
        if !path.is_file() {
            return;
        }

        // Probe OpusHead delay with gapless enabled.
        let file = File::open(&path).expect("open opus");
        let mss = MediaSourceStream::new(Box::new(file), Default::default());
        let mut hint = Hint::new();
        hint.with_extension("opus");
        let probed = symphonia::default::get_probe()
            .format(
                &hint,
                mss,
                &FormatOptions {
                    enable_gapless: true,
                    ..Default::default()
                },
                &MetadataOptions::default(),
            )
            .expect("probe opus");
        let delay = probed
            .format
            .tracks()
            .iter()
            .find(|track| track.codec_params.codec == CODEC_TYPE_OPUS)
            .and_then(|track| track.codec_params.delay)
            .unwrap_or(0);
        assert!(delay > 0, "OpusHead should expose pre-skip");

        let mut source = StreamingDecoder::open(&path).expect("open opus");
        assert_eq!(source.channels(), 2);
        // Two seconds, not a packet less: the headers never get here as packets.
        let samples = std::iter::from_fn(|| source.next_sample()).count();
        assert_eq!(samples, 2 * 96_000);

        source.seek_seconds(0.0).unwrap();
        let again = std::iter::from_fn(|| source.next_sample()).count();
        assert_eq!(again, 2 * 96_000);
    }
}
