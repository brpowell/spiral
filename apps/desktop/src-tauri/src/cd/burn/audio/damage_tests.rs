//! Damaged files are refused, and good ones that look a little odd are not.

use std::path::Path;

use super::tests::{silent_wav, write_flac};
use super::*;
use crate::file_playback::decoder::StreamingDecoder;
use crate::models::TrackMetadataUpdate;
use crate::transcoder::{encode_pcm_with_metadata, PcmStream};

const SECONDS: u32 = 8;

/// The formats tried: an MP3 with a length header, and FLAC.
const FORMATS: [&str; 2] = ["mp3", "flac"];

/// No format can shrink it, so it's spread evenly over a file.
fn noise() -> impl Iterator<Item = i16> {
    let mut state = 1u32;
    std::iter::repeat_with(move || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        (state >> 18) as i16
    })
}

fn encoded(seconds: u32, rate: u32, extension: &str) -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("good").with_extension(extension);
    let samples = noise().take((seconds * rate * 2) as usize);
    if extension == "flac" {
        let mut samples: Vec<i32> = samples.map(i32::from).collect();
        // This encoder gets files wrong that don't end with a whole block.
        samples.truncate(samples.len() / 8192 * 8192);
        write_flac(&path, rate, 2, 16, &samples);
    } else {
        let pcm = PcmStream {
            channels: 2,
            sample_rate: rate,
            samples: samples.collect(),
        };
        let no_tags = TrackMetadataUpdate::default();
        encode_pcm_with_metadata(&pcm, &path, "mp3-high", &no_tags).unwrap();
    }
    std::fs::read(path).unwrap()
}

pub fn noise_flac(seconds: u32) -> Vec<u8> {
    encoded(seconds, 44_100, "flac")
}

fn cut(good: &[u8]) -> Vec<u8> {
    good[..good.len() * 2 / 5].to_vec()
}

/// A quarter of it is zeros, from the middle on.
fn overwritten(good: &[u8]) -> Vec<u8> {
    let (start, end) = (good.len() / 2, good.len() * 3 / 4);
    let mut bytes = good.to_vec();
    bytes[start..end].fill(0);
    bytes
}

/// Prepares a disc with a silent WAV and then these bytes as a file. The seconds of the latter.
fn prepare(extension: &str, bytes: &[u8], recorded: Option<f64>) -> Result<f64, PrepareError> {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("first.wav");
    std::fs::write(&first, silent_wav(5)).unwrap();
    let second = dir.path().join("second").with_extension(extension);
    std::fs::write(&second, bytes).unwrap();
    let track = |path, recorded_seconds| BurnTrack {
        path,
        isrc: None,
        recorded_seconds,
    };
    let groups = [BurnGroup {
        tracks: vec![track(first, Some(5.0)), track(second, recorded)],
    }];
    let pcm_path = dir.path().join("disc.pcm");
    let prepared = prepare_disc_audio_at(&groups, &pcm_path, &mut |_| true);
    assert_eq!(pcm_path.exists(), prepared.is_ok());
    let disc = prepared?;
    Ok(f64::from(disc.layout.total_sectors) / 75.0 - 2.0 - 5.0)
}

#[track_caller]
fn assert_refused(prepared: Result<f64, PrepareError>) {
    match prepared {
        Err(PrepareError::Track { number: 2, message }) => {
            assert!(message.contains("damaged"), "{message}");
        }
        other => panic!("expected track 2 to be refused, got {other:?}"),
    }
}

#[track_caller]
fn assert_lasts(prepared: Result<f64, PrepareError>, expected: f64) {
    let seconds = prepared.unwrap();
    assert!((seconds - expected).abs() < 0.15, "{seconds}");
}

/// The header gives it away, whatever the library says.
fn damage_is_refused(extension: &str, rate: u32) {
    let good = encoded(SECONDS, rate, extension);
    assert_refused(prepare(extension, &cut(&good), None));
    assert_refused(prepare(extension, &overwritten(&good), Some(3.0)));
    assert_lasts(prepare(extension, &good, Some(500.0)), SECONDS.into());
}

#[test]
fn damaged_flacs_are_refused() {
    damage_is_refused("flac", 44_100);
}

#[test]
fn damaged_mp3s_are_refused() {
    damage_is_refused("mp3", 44_100);
}

#[test]
fn damaged_flacs_are_refused_when_resampling() {
    damage_is_refused("flac", 48_000);
}

#[test]
fn damaged_mp3s_are_refused_when_resampling() {
    damage_is_refused("mp3", 48_000);
}

#[test]
fn harmless_junk_is_not_damage() {
    let tag = [b"TAG".as_slice(), &[b'x'; 125]].concat();
    let junk: Vec<u8> = noise().take(20_000).map(|n| n as u8).collect();
    for extension in FORMATS {
        let good = encoded(SECONDS, 44_100, extension);
        for after in [&tag, &junk] {
            let bytes = [&good[..], after].concat();
            assert_lasts(prepare(extension, &bytes, None), SECONDS.into());
        }
        if extension == "mp3" {
            let bytes = [&[0x55; 300], &good[..]].concat();
            assert_lasts(prepare(extension, &bytes, None), SECONDS.into());
        }
    }
}

/// The first frames of an MP3 cut from a longer one can't be decoded, and it has no length header.
#[test]
fn an_mp3_without_a_length_is_held_to_the_librarys() {
    let good = encoded(SECONDS, 44_100, "mp3");
    let clip = &good[good.len() / 10..];
    let length = f64::from(SECONDS) * 0.9;
    assert_lasts(prepare("mp3", clip, Some(length)), length);
    assert_refused(prepare("mp3", &cut(clip), Some(length)));
    assert_refused(prepare("mp3", &overwritten(clip), Some(length)));
}

#[test]
fn the_other_formats_are_held_to_it_too() {
    for name in ["minimal.ogg", "minimal.opus", "moov_before_mdat.m4a"] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name);
        let extension = path.extension().unwrap().to_str().unwrap();
        let bytes = std::fs::read(&path).unwrap();
        // Some are shorter than a CD track may be, which shows once all of it is decoded.
        match prepare(extension, &bytes, None) {
            Ok(_) | Err(PrepareError::Layout(LayoutError::TrackTooShort { track: 2, .. })) => {}
            other => panic!("{name}: {other:?}"),
        }
        let error = prepare(extension, &cut(&bytes), None).unwrap_err();
        assert!(
            matches!(error, PrepareError::Track { number: 2, .. }),
            "{name}: {error}"
        );
    }
    let error = prepare("wav", &cut(&silent_wav(9)), None).unwrap_err();
    assert!(
        matches!(error, PrepareError::Track { number: 2, .. }),
        "{error}"
    );
}

#[test]
fn playback_still_makes_do_with_a_damaged_file() {
    let dir = tempfile::tempdir().unwrap();
    for extension in FORMATS {
        let good = encoded(SECONDS, 44_100, extension);
        for (bytes, left) in [(cut(&good), 0.4), (overwritten(&good), 0.75)] {
            let path = dir.path().join("damaged").with_extension(extension);
            std::fs::write(&path, bytes).unwrap();
            let mut source = StreamingDecoder::open(&path).unwrap();
            let samples = std::iter::from_fn(|| source.next_sample()).count();
            let seconds = samples as f64 / 88_200.0;
            let expected = left * f64::from(SECONDS);
            assert!((seconds - expected).abs() < 0.3, "{extension}: {seconds}");
            assert_eq!(source.take_read_error(), None);
        }
    }
}
