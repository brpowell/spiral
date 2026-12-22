//! End-to-end tests: generated tones in, CD PCM and a disc layout out.

use std::collections::HashMap;
use std::f64::consts::TAU;
use std::io::Cursor;

use super::layout::{CD_SAMPLE_RATE, FRAMES_PER_SECTOR};
use super::*;

/// An in-memory source of interleaved `f32` samples.
struct Tone {
    rate: u32,
    channels: u16,
    bits: Option<u32>,
    samples: Vec<f32>,
    position: usize,
    fail_at: Option<usize>,
}

impl PcmSource for Tone {
    fn sample_rate(&self) -> u32 {
        self.rate
    }
    fn channels(&self) -> u16 {
        self.channels
    }
    fn source_bits_per_sample(&self) -> Option<u32> {
        self.bits
    }
    fn next_sample(&mut self) -> Option<f32> {
        if self.fail_at == Some(self.position) {
            return None;
        }
        let sample = self.samples.get(self.position).copied();
        self.position += 1;
        sample
    }
    fn take_read_error(&mut self) -> Option<String> {
        (self.fail_at == Some(self.position)).then(|| "read failed".to_string())
    }
}

#[derive(Clone)]
struct ToneSpec {
    rate: u32,
    channels: u16,
    bits: Option<u32>,
    frames: usize,
    /// Sine frequency in Hz, with phase carried on from `phase_frame` (at `rate`), so
    /// tracks cut from one tone join seamlessly.
    hz: f64,
    phase_frame: usize,
    amplitude: f64,
    fail_at: Option<usize>,
}

impl ToneSpec {
    fn cd(frames: usize) -> Self {
        Self {
            rate: CD_SAMPLE_RATE,
            channels: 2,
            bits: Some(16),
            frames,
            hz: 1_000.0,
            phase_frame: 0,
            amplitude: 0.5,
            fail_at: None,
        }
    }

    /// The tone's value at `frame` of this track, quantized to `bits` like a real file.
    fn value(&self, frame: usize, channel: u16) -> f32 {
        let t = (self.phase_frame + frame) as f64 / f64::from(self.rate);
        // Right channel at a different level, so swapped channels would show.
        let level = if channel == 0 { 1.0 } else { 0.5 };
        let value = self.amplitude * level * (TAU * self.hz * t).sin();
        match self.bits {
            Some(bits) => {
                let scale = f64::from(1u32 << (bits - 1));
                ((value * scale).round() / scale) as f32
            }
            None => value as f32,
        }
    }

    fn source(&self) -> Tone {
        let samples = (0..self.frames)
            .flat_map(|frame| (0..self.channels).map(move |ch| self.value(frame, ch)))
            .collect();
        Tone {
            rate: self.rate,
            channels: self.channels,
            bits: self.bits,
            samples,
            position: 0,
            fail_at: self.fail_at.map(|frame| frame * self.channels as usize),
        }
    }
}

/// Burns `groups` of tones to memory; returns the layout and the PCM as stereo frames.
fn burn(groups: &[Vec<ToneSpec>]) -> Result<(DiscLayout, Vec<[i16; 2]>), PrepareError> {
    let mut specs = HashMap::new();
    let burn_groups: Vec<BurnGroup> = groups
        .iter()
        .enumerate()
        .map(|(g, group)| BurnGroup {
            tracks: group
                .iter()
                .enumerate()
                .map(|(t, spec)| {
                    let path = PathBuf::from(format!("g{g}t{t}"));
                    specs.insert(path.clone(), spec.clone());
                    BurnTrack {
                        path,
                        isrc: None,
                        recorded_seconds: None,
                    }
                })
                .collect(),
        })
        .collect();
    let mut open = |track: &BurnTrack| -> Result<Box<dyn PcmSource>, String> {
        Ok(Box::new(specs[&track.path].source()))
    };
    let (layout, out) = write_disc(&burn_groups, &mut open, Cursor::new(Vec::new()))?;
    let bytes = out.into_inner();
    assert_eq!(bytes.len() as u64, layout.total_bytes());
    let frames = bytes
        .chunks_exact(4)
        .map(|b| {
            [
                i16::from_le_bytes([b[0], b[1]]),
                i16::from_le_bytes([b[2], b[3]]),
            ]
        })
        .collect();
    Ok((layout, frames))
}

fn to_i16(value: f32) -> i16 {
    (f64::from(value) * 32_768.0).round() as i16
}

/// File frame where the first group's audio begins after `groups` gaps.
fn audio_start(groups: usize) -> u64 {
    GROUP_GAP_FRAMES * groups as u64
}

#[test]
fn a_cd_format_group_is_copied_bit_for_bit_with_nothing_added_or_dropped() {
    // Odd lengths so no track boundary falls on a sector.
    let lengths = [441_001, 300_293, 220_587];
    let mut phase = 0;
    let group: Vec<ToneSpec> = lengths
        .iter()
        .map(|&frames| {
            let spec = ToneSpec {
                phase_frame: phase,
                ..ToneSpec::cd(frames)
            };
            phase += frames;
            spec
        })
        .collect();
    let (layout, pcm) = burn(std::slice::from_ref(&group)).unwrap();

    let total: u64 = lengths.iter().map(|&n| n as u64).sum();
    let audio = audio_start(1) as usize..(audio_start(1) + total) as usize;
    assert!(pcm[..audio.start].iter().all(|f| *f == [0, 0]));
    assert!(pcm[audio.end..].iter().all(|f| *f == [0, 0]));
    assert_eq!(
        layout.total_sectors as u64,
        (audio.end as u64).div_ceil(588)
    );

    // The group reads back as one unbroken tone, exactly as the sources held it.
    let whole = ToneSpec::cd(total as usize);
    for (offset, frame) in pcm[audio].iter().enumerate() {
        assert_eq!(
            *frame,
            [
                to_i16(whole.value(offset, 0)),
                to_i16(whole.value(offset, 1))
            ],
            "frame {offset}"
        );
    }

    // Each track starts within half a sector of its true boundary.
    let mut truth = audio_start(1);
    for (track, frames) in layout.tracks.iter().zip(lengths) {
        let placed = u64::from(track.start_sector) * FRAMES_PER_SECTOR;
        assert!(placed.abs_diff(truth) <= FRAMES_PER_SECTOR / 2);
        truth += frames as u64;
    }
    assert_eq!(
        layout
            .tracks
            .iter()
            .map(|t| t.pregap_sectors)
            .collect::<Vec<_>>(),
        vec![150, 0, 0]
    );
}

#[test]
fn groups_are_separated_by_exactly_two_seconds_of_silence() {
    let a = ToneSpec::cd(200_001);
    let b = ToneSpec::cd(300_003);
    let (layout, pcm) = burn(&[vec![a.clone()], vec![b.clone()]]).unwrap();

    let a_start = GROUP_GAP_FRAMES as usize;
    let a_end = a_start + a.frames;
    let b_start = a_end + GROUP_GAP_FRAMES as usize;
    let b_end = b_start + b.frames;
    assert_eq!(pcm[a_start][0], to_i16(a.value(0, 0)));
    assert_eq!(pcm[a_end - 1][0], to_i16(a.value(a.frames - 1, 0)));
    assert!(pcm[a_end..b_start].iter().all(|f| *f == [0, 0]));
    assert_eq!(pcm[b_start][1], to_i16(b.value(0, 1)));
    assert_eq!(pcm[b_end - 1][1], to_i16(b.value(b.frames - 1, 1)));
    assert!(pcm[b_end..].iter().all(|f| *f == [0, 0]));
    assert!(pcm.len() - b_end < FRAMES_PER_SECTOR as usize);

    assert_eq!(layout.tracks[1].pregap_sectors, 150);
    let b_placed = u64::from(layout.tracks[1].start_sector) * FRAMES_PER_SECTOR;
    assert!(b_placed.abs_diff(b_start as u64) <= FRAMES_PER_SECTOR / 2);
}

#[test]
fn mono_is_copied_to_both_channels() {
    let mono = ToneSpec {
        channels: 1,
        ..ToneSpec::cd(200_000)
    };
    let (_, pcm) = burn(&[vec![mono.clone()]]).unwrap();
    let audio = &pcm[GROUP_GAP_FRAMES as usize..][..mono.frames];
    for (frame, out) in audio.iter().enumerate() {
        let expected = to_i16(mono.value(frame, 0));
        assert_eq!(*out, [expected, expected]);
    }
}

#[test]
fn twenty_four_bit_audio_is_dithered_to_sixteen() {
    let deep = ToneSpec {
        bits: Some(24),
        amplitude: 0.3,
        ..ToneSpec::cd(200_000)
    };
    let (_, pcm) = burn(&[vec![deep.clone()]]).unwrap();
    let audio = &pcm[GROUP_GAP_FRAMES as usize..][..deep.frames];

    let mut differs_from_rounding = 0;
    let mut error_sum = 0.0;
    for (frame, out) in audio.iter().enumerate() {
        let exact = f64::from(deep.value(frame, 0)) * 32_768.0;
        let error = f64::from(out[0]) - exact;
        assert!(error.abs() <= 1.5, "frame {frame}: {error}");
        error_sum += error;
        if out[0] != exact.round() as i16 {
            differs_from_rounding += 1;
        }
    }
    // Dither, not plain rounding, and no DC offset.
    assert!(differs_from_rounding > deep.frames / 10);
    assert!((error_sum / deep.frames as f64).abs() < 0.02);
}

#[test]
fn lossy_audio_at_cd_rate_is_dithered() {
    let lossy = ToneSpec {
        bits: None,
        ..ToneSpec::cd(200_000)
    };
    let (_, pcm) = burn(&[vec![lossy.clone()]]).unwrap();
    let audio = &pcm[GROUP_GAP_FRAMES as usize..][..lossy.frames];
    for (frame, out) in audio.iter().enumerate() {
        let exact = f64::from(lossy.value(frame, 1)) * 32_768.0;
        assert!((f64::from(out[1]) - exact).abs() <= 1.5);
    }
}

/// 48 kHz tracks cut from one continuous 1 kHz tone.
fn tone_48k(lengths: &[usize]) -> Vec<ToneSpec> {
    let mut phase = 0;
    lengths
        .iter()
        .map(|&frames| {
            let spec = ToneSpec {
                rate: 48_000,
                bits: Some(24),
                frames,
                phase_frame: phase,
                ..ToneSpec::cd(frames)
            };
            phase += frames;
            spec
        })
        .collect()
}

fn to_cd(frames: u64, rate: u64) -> u64 {
    (frames * 44_100 * 2 + rate) / (2 * rate)
}

#[test]
fn resampled_groups_keep_the_tone_and_add_up_exactly() {
    let lengths = [480_011, 240_007, 300_001];
    let group = tone_48k(&lengths);
    let (layout, pcm) = burn(std::slice::from_ref(&group)).unwrap();

    let total_in: u64 = lengths.iter().map(|&n| n as u64).sum();
    let total_out = to_cd(total_in, 48_000);
    let start = GROUP_GAP_FRAMES as usize;
    let end = start + total_out as usize;
    assert!(pcm[end..].iter().all(|f| *f == [0, 0]));
    assert_eq!(layout.total_sectors as u64, (end as u64).div_ceil(588));

    // The output is the same 1 kHz tone at 44.1 kHz, continuous across the track joins.
    // Skip the very edges, where the filter sees silence before and after the group.
    let mut worst: f64 = 0.0;
    for (offset, frame) in pcm[start..end].iter().enumerate().skip(2_000) {
        if offset + 2_000 > total_out as usize {
            break;
        }
        let t = offset as f64 / 44_100.0;
        let ideal = 0.5 * (TAU * 1_000.0 * t).sin() * 32_768.0;
        worst = worst.max((f64::from(frame[0]) - ideal).abs());
        worst = worst.max((f64::from(frame[1]) - ideal * 0.5).abs());
    }
    assert!(worst < 4.0, "worst error {worst} LSB");

    // Track starts land within half a sector of where their audio really begins.
    let mut cumulative = 0;
    for (track, frames) in layout.tracks.iter().zip(lengths) {
        let truth = start as u64 + to_cd(cumulative, 48_000);
        let placed = u64::from(track.start_sector) * FRAMES_PER_SECTOR;
        assert!(placed.abs_diff(truth) <= FRAMES_PER_SECTOR / 2);
        cumulative += frames as u64;
    }
}

#[test]
fn mixed_rates_in_one_group_add_up_exactly() {
    let mut group = vec![ToneSpec::cd(200_001)];
    group.extend(tone_48k(&[240_013]));
    group.push(ToneSpec {
        rate: 96_000,
        bits: Some(24),
        ..ToneSpec::cd(480_017)
    });
    group.push(ToneSpec::cd(200_003));
    let (layout, pcm) = burn(&[group]).unwrap();

    let total = 200_001 + to_cd(240_013, 48_000) + to_cd(480_017, 96_000) + 200_003;
    let end = GROUP_GAP_FRAMES + total;
    assert_eq!(layout.total_frames(), end.div_ceil(588) * 588);
    assert_eq!(pcm.len() as u64, layout.total_frames());
    // The last track is CD audio again, so its final sample sits exactly at the end.
    let last = ToneSpec::cd(200_003);
    assert_eq!(pcm[end as usize - 1][0], to_i16(last.value(200_002, 0)));
    assert_eq!(pcm[end as usize], [0, 0]);
}

#[test]
fn a_read_error_fails_the_burn() {
    let broken = ToneSpec {
        fail_at: Some(1_000),
        ..ToneSpec::cd(200_000)
    };
    let err = burn(&[vec![ToneSpec::cd(200_000), broken]]).unwrap_err();
    assert!(err.to_string().contains("read failed"), "{err}");
    assert!(matches!(err, PrepareError::Track { number: 2, .. }));
}

#[test]
fn rejects_discs_that_cannot_be_laid_out_before_decoding() {
    assert!(burn(&[]).is_err());
    assert!(burn(&[vec![ToneSpec::cd(200_000)], vec![]]).is_err());
}

// Real files through the real decoder.

fn write_wav_16(path: &Path, rate: u32, channels: u16, samples: &[i16]) {
    let data_len = (samples.len() * 2) as u32;
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&channels.to_le_bytes());
    bytes.extend_from_slice(&rate.to_le_bytes());
    bytes.extend_from_slice(&(rate * u32::from(channels) * 2).to_le_bytes());
    bytes.extend_from_slice(&(channels * 2).to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len.to_le_bytes());
    for sample in samples {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    std::fs::write(path, bytes).unwrap();
}

pub(super) fn write_flac(path: &Path, rate: u32, channels: usize, bits: usize, samples: &[i32]) {
    use flacenc::component::BitRepr;
    use flacenc::error::Verify;

    let mut config = flacenc::config::Encoder::default();
    config.block_size = 4096;
    let config = config.into_verified().unwrap();
    let source = flacenc::source::MemSource::from_samples(samples, channels, bits, rate as usize);
    let stream = flacenc::encode_with_fixed_block_size(&config, source, config.block_size).unwrap();
    let mut sink = flacenc::bitsink::ByteSink::with_capacity(stream.count_bits());
    stream.write(&mut sink).unwrap();
    std::fs::write(path, sink.as_slice()).unwrap();
}

#[test]
fn prepares_real_files_into_a_temp_pcm_file() {
    let dir = tempfile::tempdir().unwrap();

    // 16-bit stereo WAV at 44.1 kHz: must come through bit for bit.
    let wav = ToneSpec::cd(176_401);
    let wav_samples: Vec<i16> = (0..wav.frames)
        .flat_map(|f| [to_i16(wav.value(f, 0)), to_i16(wav.value(f, 1))])
        .collect();
    let wav_path = dir.path().join("a.wav");
    write_wav_16(&wav_path, 44_100, 2, &wav_samples);

    // 24-bit mono FLAC at 48 kHz: upmixed, resampled and dithered.
    let flac_frames = 48 * 4096;
    let flac_samples: Vec<i32> = (0..flac_frames)
        .map(|f| {
            let t = f as f64 / 48_000.0;
            (0.25 * (TAU * 440.0 * t).sin() * 8_388_608.0).round() as i32
        })
        .collect();
    let flac_path = dir.path().join("b.flac");
    write_flac(&flac_path, 48_000, 1, 24, &flac_samples);

    let groups = [BurnGroup {
        tracks: vec![
            BurnTrack {
                path: wav_path,
                isrc: Some("GBAYE0000001".into()),
                recorded_seconds: None,
            },
            BurnTrack {
                path: flac_path,
                isrc: None,
                recorded_seconds: None,
            },
        ],
    }];
    let pcm_path = dir.path().join("disc.pcm");
    let prepared = prepare_disc_audio_at(&groups, &pcm_path, &mut |_| true).unwrap();
    let bytes = std::fs::read(&prepared.pcm_path).unwrap();
    assert_eq!(bytes.len() as u64, prepared.layout.total_bytes());

    let frame = |i: usize| {
        let b = &bytes[i * 4..i * 4 + 4];
        [
            i16::from_le_bytes([b[0], b[1]]),
            i16::from_le_bytes([b[2], b[3]]),
        ]
    };
    let start = GROUP_GAP_FRAMES as usize;
    for f in (0..wav.frames).step_by(97) {
        assert_eq!(
            frame(start + f),
            [wav_samples[f * 2], wav_samples[f * 2 + 1]]
        );
    }

    let flac_out = to_cd(flac_frames as u64, 48_000);
    let end = start as u64 + wav.frames as u64 + flac_out;
    assert_eq!(prepared.layout.total_sectors as u64, end.div_ceil(588));
    // Mono came out on both channels (dither is per channel, so allow a step).
    let mid = start + wav.frames + flac_out as usize / 2;
    let [l, r] = frame(mid);
    assert!((i32::from(l) - i32::from(r)).abs() <= 2);
    assert!(l.unsigned_abs() > 100 || frame(mid + 25)[0].unsigned_abs() > 100);

    assert_eq!(
        prepared.layout.tracks[0].isrc.as_deref(),
        Some("GBAYE0000001")
    );

    drop(prepared);
    assert!(
        !pcm_path.exists(),
        "the PCM file goes with the PreparedDisc"
    );
}

#[test]
fn a_24_bit_wav_is_dithered_to_16_bits() {
    use crate::test_fixtures::wav::{encode_samples, WavSpec};

    let dir = tempfile::tempdir().unwrap();
    let wav_path = dir.path().join("deep.wav");
    // A constant level a quarter of the way between two 16-bit steps.
    let level = 100.25;
    let frames = 200_000;
    let spec = WavSpec::pcm(24, 2, 44_100);
    let samples = vec![level / 32_768.0; frames * 2];
    spec.write(&wav_path, &encode_samples(&spec, &samples));

    let groups = [BurnGroup {
        tracks: vec![BurnTrack {
            path: wav_path,
            isrc: None,
            recorded_seconds: None,
        }],
    }];
    let prepared =
        prepare_disc_audio_at(&groups, &dir.path().join("disc.pcm"), &mut |_| true).unwrap();
    let bytes = std::fs::read(&prepared.pcm_path).unwrap();
    let start = GROUP_GAP_FRAMES as usize * 4;
    let out: Vec<f64> = bytes[start..start + frames * 4]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&b| f64::from(i16::from_le_bytes(b)))
        .collect();

    // Rounding or truncating would give 100 throughout; dither varies it and keeps the
    // average at the level the 24-bit file held.
    assert!(out.iter().any(|&s| s != out[0]));
    assert!(out.iter().all(|s| (s - level).abs() <= 1.5));
    let mean = out.iter().sum::<f64>() / out.len() as f64;
    assert!((mean - level).abs() < 0.01, "mean {mean}");
}

#[test]
fn a_file_that_will_not_open_leaves_no_pcm_behind() {
    let dir = tempfile::tempdir().unwrap();
    let pcm_path = dir.path().join("disc.pcm");
    let groups = [BurnGroup {
        tracks: vec![BurnTrack {
            path: dir.path().join("missing.flac"),
            isrc: None,
            recorded_seconds: None,
        }],
    }];
    let err = prepare_disc_audio_at(&groups, &pcm_path, &mut |_| true).unwrap_err();
    assert!(err.to_string().contains("missing.flac"), "{err}");
    assert!(matches!(err, PrepareError::Track { number: 1, .. }));
    assert!(!pcm_path.exists());
}

#[test]
fn preparing_can_be_watched_and_stopped() {
    let dir = tempfile::tempdir().unwrap();
    let track = dir.path().join("long.wav");
    std::fs::write(&track, silent_wav(60)).unwrap();
    let groups = [BurnGroup {
        tracks: vec![BurnTrack {
            path: track,
            isrc: None,
            recorded_seconds: None,
        }],
    }];
    let pcm_path = dir.path().join("disc.pcm");

    let mut seen = Vec::new();
    let mut watch = |bytes| {
        seen.push(bytes);
        true
    };
    let prepared = prepare_disc_audio_at(&groups, &pcm_path, &mut watch).unwrap();
    assert!(seen.len() > 5 && seen.is_sorted());
    assert!(*seen.last().unwrap() <= prepared.layout.total_bytes());
    drop(prepared);

    let stopped = prepare_disc_audio_at(&groups, &pcm_path, &mut |bytes| bytes < 3_000_000);
    assert_eq!(stopped.unwrap_err(), PrepareError::Cancelled);
    assert!(!pcm_path.exists());
}

/// A silent 16-bit stereo WAV file.
pub(super) fn silent_wav(seconds: u32) -> Vec<u8> {
    let data = seconds * 176_400;
    let mut wav = b"RIFF".to_vec();
    wav.extend((36 + data).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend([1, 0, 2, 0]);
    wav.extend(44_100u32.to_le_bytes());
    wav.extend(176_400u32.to_le_bytes());
    wav.extend([4, 0, 16, 0]);
    wav.extend(b"data");
    wav.extend(data.to_le_bytes());
    wav.resize(wav.len() + data as usize, 0);
    wav
}

#[test]
fn only_old_leftovers_are_removed() {
    let dir = tempfile::tempdir().unwrap();
    let file = |name: &str, age_hours: u64| {
        let path = dir.path().join(name);
        let made = File::create(&path).unwrap();
        let age = std::time::Duration::from_secs(age_hours * 3600);
        made.set_modified(std::time::SystemTime::now() - age)
            .unwrap();
        path
    };
    let old = file("spiral-cd-burn-1.pcm", 48);
    let recent = file("spiral-cd-burn-2.pcm", 1);
    let other = file("somebody-elses.pcm", 48);
    remove_leftovers(dir.path());
    assert!(!old.exists() && recent.exists() && other.exists());
}
