//! Streams decoded tracks into one file of CD audio: 44.1 kHz, 16-bit, stereo,
//! little-endian, interleaved.
//!
//! Tracks are converted one sample at a time, so a long mix never sits in memory.
//! A gapless group is written as one continuous stream: consecutive tracks at the same
//! sample rate share one resampler, so its filter runs straight across the joins
//! instead of fading each track in and out.

use std::io::Write;
use std::panic::{catch_unwind, AssertUnwindSafe};

use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Indexing, Resampler};

use super::layout::CD_SAMPLE_RATE;
use super::quantize::{quantize_exact, TpdfDither};
use super::BurnTrack;
use crate::file_playback::decoder::StreamingDecoder;

/// Decoded audio from one source file, as interleaved `f32` samples in [-1, 1].
pub trait PcmSource {
    fn sample_rate(&self) -> u32;
    /// 1 (mono) or 2 (stereo); the decoder already downmixes anything wider.
    fn channels(&self) -> u16;
    /// Bit depth of integer PCM, or `None` for lossy sources.
    fn source_bits_per_sample(&self) -> Option<u32>;
    fn next_sample(&mut self) -> Option<f32>;
    /// Why `next_sample` stopped early, if it did.
    fn take_read_error(&mut self) -> Option<String>;
}

/// A file that has to be all there. Playback makes do with what it can get out of a damaged one,
/// but a disc with a piece missing can't be put right.
pub struct WholeFile {
    decoder: StreamingDecoder,
    panicked: Option<String>,
    recorded_seconds: Option<f64>,
}

impl WholeFile {
    pub fn open(track: &BurnTrack) -> Result<Self, String> {
        Ok(Self {
            decoder: catch_panic(|| StreamingDecoder::open_whole(&track.path))??,
            panicked: None,
            recorded_seconds: track.recorded_seconds,
        })
    }
}

/// Some damage makes a decoder panic, which is no reason to give up without saying which track.
fn catch_panic<T>(decode: impl FnOnce() -> T) -> Result<T, String> {
    catch_unwind(AssertUnwindSafe(decode))
        .map_err(|_| "The file is damaged: the decoder can't cope with it".to_string())
}

impl PcmSource for WholeFile {
    fn sample_rate(&self) -> u32 {
        self.decoder.sample_rate()
    }

    fn channels(&self) -> u16 {
        self.decoder.channels()
    }

    fn source_bits_per_sample(&self) -> Option<u32> {
        self.decoder.source_bits_per_sample()
    }

    fn next_sample(&mut self) -> Option<f32> {
        if self.panicked.is_some() {
            return None;
        }
        catch_panic(|| self.decoder.next_sample()).unwrap_or_else(|err| {
            self.panicked = Some(err);
            None
        })
    }

    /// Only asked once the samples have run out, so this is where the file is judged.
    fn take_read_error(&mut self) -> Option<String> {
        if self.panicked.is_some() {
            return self.panicked.clone();
        }
        self.decoder.take_read_error().or_else(|| {
            let damage = self.decoder.damage(self.recorded_seconds)?;
            Some(format!("The file is damaged: {damage}"))
        })
    }
}

/// How errors about the output, rather than a track, start.
pub const WRITE_FAILED: &str = "Couldn't write the CD audio file";

/// Input frames per resampler call.
const RESAMPLER_CHUNK_FRAMES: usize = 1024;

/// Writes CD audio frames and counts them.
pub struct CdPcmWriter<W: Write> {
    out: W,
    frames: u64,
    dither: TpdfDither,
}

impl<W: Write> CdPcmWriter<W> {
    pub fn new(out: W) -> Self {
        Self {
            out,
            frames: 0,
            dither: TpdfDither::default(),
        }
    }

    /// Frames written so far.
    pub fn frames(&self) -> u64 {
        self.frames
    }

    pub fn into_inner(self) -> W {
        self.out
    }

    pub fn write_silence(&mut self, frames: u64) -> Result<(), String> {
        const ZEROS: [u8; 4096] = [0; 4096];
        let mut bytes = frames * 4;
        while bytes > 0 {
            let n = bytes.min(ZEROS.len() as u64) as usize;
            self.out.write_all(&ZEROS[..n]).map_err(write_failure)?;
            bytes -= n as u64;
        }
        self.frames += frames;
        Ok(())
    }

    fn write_frame(&mut self, left: i16, right: i16) -> Result<(), String> {
        let l = left.to_le_bytes();
        let r = right.to_le_bytes();
        self.out
            .write_all(&[l[0], l[1], r[0], r[1]])
            .map_err(write_failure)?;
        self.frames += 1;
        Ok(())
    }

    fn write_exact(&mut self, [left, right]: [f32; 2]) -> Result<(), String> {
        self.write_frame(quantize_exact(left), quantize_exact(right))
    }

    fn write_dithered(&mut self, left: f64, right: f64) -> Result<(), String> {
        let left = self.dither.quantize(left);
        let right = self.dither.quantize(right);
        self.write_frame(left, right)
    }

    /// Writes one gapless group and returns each track's length in CD frames.
    ///
    /// `open(i)` opens the group's track `i`; tracks are opened one at a time, in order.
    /// The lengths always add up to exactly the frames written.
    pub fn write_group(
        &mut self,
        track_count: usize,
        open: &mut dyn FnMut(usize) -> Result<Box<dyn PcmSource>, String>,
    ) -> Result<Vec<u64>, String> {
        let mut lengths = Vec::with_capacity(track_count);
        let mut run: Option<ResampleRun> = None;

        for index in 0..track_count {
            let mut source = open(index)?;
            let rate = source.sample_rate();
            if rate == 0 {
                return Err(format!("Track {} has no sample rate", index + 1));
            }
            if !matches!(source.channels(), 1 | 2) {
                return Err(format!(
                    "Track {} has {} channels",
                    index + 1,
                    source.channels()
                ));
            }

            if run.as_ref().is_some_and(|run| run.rate != rate) {
                if let Some(run) = run.take() {
                    lengths.extend(run.finish(self)?);
                }
            }

            if rate == CD_SAMPLE_RATE {
                lengths.push(self.copy_track(source.as_mut())?);
                continue;
            }

            let run = match &mut run {
                Some(run) => run,
                None => run.insert(ResampleRun::new(rate)?),
            };
            run.start_track();
            while let Some(frame) = next_frame(source.as_mut())? {
                run.push(frame, self)?;
            }
        }

        if let Some(run) = run {
            lengths.extend(run.finish(self)?);
        }
        Ok(lengths)
    }

    /// A 44.1 kHz track: 16-bit (or shallower) PCM is copied bit for bit, anything
    /// deeper or lossy is dithered down.
    fn copy_track(&mut self, source: &mut dyn PcmSource) -> Result<u64, String> {
        let exact = source
            .source_bits_per_sample()
            .is_some_and(|bits| bits <= 16);
        let start = self.frames;
        while let Some(frame) = next_frame(source)? {
            if exact {
                self.write_exact(frame)?;
            } else {
                self.write_dithered(f64::from(frame[0]), f64::from(frame[1]))?;
            }
        }
        Ok(self.frames - start)
    }
}

/// The next stereo frame; mono is copied to both channels.
fn next_frame(source: &mut dyn PcmSource) -> Result<Option<[f32; 2]>, String> {
    let Some(left) = source.next_sample() else {
        return source.take_read_error().map_or(Ok(None), Err);
    };
    if source.channels() == 1 {
        return Ok(Some([left, left]));
    }
    match source.next_sample() {
        Some(right) => Ok(Some([left, right])),
        None => match source.take_read_error() {
            Some(err) => Err(err),
            // A stream that ends mid-frame: keep the frame rather than drop a sample.
            None => Ok(Some([left, left])),
        },
    }
}

/// Consecutive tracks at one non-CD sample rate, resampled as one stream.
struct ResampleRun {
    rate: u32,
    resampler: Fft<f64>,
    input: Vec<f64>,
    output: Vec<f64>,
    /// Output frames still to drop for the resampler's delay.
    delay_left: usize,
    /// Input frames fed so far.
    in_frames: u64,
    /// Input frame where each track starts.
    track_starts: Vec<u64>,
    /// Output frames written so far, and the most to write (set once input ends).
    out_frames: u64,
    out_limit: Option<u64>,
}

impl ResampleRun {
    fn new(rate: u32) -> Result<Self, String> {
        let resampler = Fft::<f64>::new(
            rate as usize,
            CD_SAMPLE_RATE as usize,
            RESAMPLER_CHUNK_FRAMES,
            2,
            FixedSync::Input,
        )
        .map_err(|err| format!("Can't resample {rate} Hz audio: {err}"))?;
        let input = Vec::with_capacity(resampler.input_frames_max() * 2);
        let output = vec![0.0; resampler.output_frames_max() * 2];
        let delay_left = resampler.output_delay();
        Ok(Self {
            rate,
            resampler,
            input,
            output,
            delay_left,
            in_frames: 0,
            track_starts: Vec::new(),
            out_frames: 0,
            out_limit: None,
        })
    }

    fn start_track(&mut self) {
        self.track_starts.push(self.in_frames);
    }

    fn push<W: Write>(
        &mut self,
        [left, right]: [f32; 2],
        writer: &mut CdPcmWriter<W>,
    ) -> Result<(), String> {
        self.input.push(f64::from(left));
        self.input.push(f64::from(right));
        self.in_frames += 1;
        if self.input.len() / 2 >= self.resampler.input_frames_next() {
            self.process(None, writer)?;
        }
        Ok(())
    }

    /// Resamples what is buffered. `partial` is set once input has run out: the
    /// resampler pads the missing frames with silence.
    fn process<W: Write>(
        &mut self,
        partial: Option<usize>,
        writer: &mut CdPcmWriter<W>,
    ) -> Result<(), String> {
        let in_frames = self.input.len() / 2;
        let input = InterleavedSlice::new(&self.input[..], 2, in_frames)
            .map_err(|err| format!("Resampler input: {err}"))?;
        let out_capacity = self.output.len() / 2;
        let mut output = InterleavedSlice::new_mut(&mut self.output[..], 2, out_capacity)
            .map_err(|err| format!("Resampler output: {err}"))?;
        let indexing = partial.map(|frames| Indexing::new().partial_len(frames));
        let (_, produced) = self
            .resampler
            .process_into_buffer(&input, &mut output, indexing.as_ref())
            .map_err(|err| format!("Resampling failed: {err}"))?;
        self.input.clear();

        let skip = self.delay_left.min(produced);
        self.delay_left -= skip;
        for frame in self.output[skip * 2..produced * 2].chunks_exact(2) {
            if self.out_limit.is_some_and(|limit| self.out_frames >= limit) {
                break;
            }
            writer.write_dithered(frame[0], frame[1])?;
            self.out_frames += 1;
        }
        Ok(())
    }

    /// Flushes the resampler and returns each track's length in CD frames.
    fn finish<W: Write>(mut self, writer: &mut CdPcmWriter<W>) -> Result<Vec<u64>, String> {
        let target = self.to_cd_frames(self.in_frames);
        self.out_limit = Some(target);
        if !self.input.is_empty() {
            self.process(Some(self.input.len() / 2), writer)?;
        }
        while self.out_frames < target {
            self.process(Some(0), writer)?;
        }

        let mut ends = self.track_starts[1..].to_vec();
        ends.push(self.in_frames);
        Ok(self
            .track_starts
            .iter()
            .zip(ends)
            .map(|(&start, end)| self.to_cd_frames(end) - self.to_cd_frames(start))
            .collect())
    }

    /// `frames` at this run's rate, as the nearest whole number of CD frames.
    fn to_cd_frames(&self, frames: u64) -> u64 {
        let rate = u128::from(self.rate);
        let scaled = (u128::from(frames) * u128::from(CD_SAMPLE_RATE) * 2 + rate) / (2 * rate);
        scaled as u64
    }
}

fn write_failure(err: std::io::Error) -> String {
    format!("{WRITE_FAILED}: {err}")
}
