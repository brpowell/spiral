//! Frames keyed by their time in the track.
//!
//! A client that taps audio as it is decoded sees it ahead of what is heard: on iOS about 190 ms
//! on the speaker, and over AirPlay up to two minutes ahead, in bursts at several times real
//! time. Analysing the newest samples would draw audio that hasn't been heard yet. Instead the
//! timeline analyses every 1/60 s of audio when it arrives and the client draws the frame for
//! what is playing now.

use std::collections::VecDeque;

use crate::spectrum::{SpectrumAnalyser, FRAME_BYTES};

/// Frames made per second of audio, like the desktop's analyser thread.
pub const FRAMES_PER_SECOND: f64 = 60.0;

/// How far a push may start from where the last one ended before the timeline treats it as a
/// seek or a new item and starts again.
const CONTINUITY_SECONDS: f64 = 0.05;

/// How old the newest frame at or before a time may be and still be drawn for it. Past this
/// there is a gap (no audio arrived for that time yet), and the client draws nothing.
const MATCH_SECONDS: f64 = 0.1;

/// The most frames kept: 150 s of audio, about 3.5 MB. AirPlay buffers up to ~130 s ahead.
const DEFAULT_MAX_FRAMES: usize = 150 * 60;

/// Analysed frames for one stream of audio, keyed by item time in seconds.
pub struct FrameTimeline {
    sample_rate: f64,
    analyser: SpectrumAnalyser,
    /// The item time of the first sample since the last reset; `None` before it.
    origin: Option<f64>,
    /// Samples pushed since `origin`. Times are counted from it, so they don't drift however
    /// the audio is split into pushes.
    pushed: u64,
    /// Samples still to push before the next frame is made.
    until_frame: f64,
    /// Frames oldest first, with strictly increasing times.
    frames: VecDeque<(f64, [u8; FRAME_BYTES])>,
    max_frames: usize,
}

impl FrameTimeline {
    /// A timeline for mono audio at `sample_rate` Hz. A rate that isn't positive and finite
    /// makes a timeline that ignores every push.
    pub fn new(sample_rate: f64) -> Self {
        Self::with_capacity(sample_rate, DEFAULT_MAX_FRAMES)
    }

    /// As [`FrameTimeline::new`], keeping at most `max_frames` frames (at least one).
    pub fn with_capacity(sample_rate: f64, max_frames: usize) -> Self {
        let sample_rate = if sample_rate.is_finite() && sample_rate > 0.0 {
            sample_rate
        } else {
            0.0
        };
        Self {
            sample_rate,
            analyser: SpectrumAnalyser::new(),
            origin: None,
            pushed: 0,
            until_frame: sample_rate / FRAMES_PER_SECOND,
            frames: VecDeque::new(),
            max_frames: max_frames.max(1),
        }
    }

    /// Adds mono samples whose first one plays at `start` seconds into the item. A push that
    /// doesn't follow on from the last one (a seek, a new item) drops every frame and starts
    /// the analysis again, smoothing included.
    pub fn push(&mut self, samples: &[f32], start: f64) {
        if self.sample_rate == 0.0 || !start.is_finite() || samples.is_empty() {
            return;
        }
        if self
            .next_time()
            .is_some_and(|next| (start - next).abs() > CONTINUITY_SECONDS)
        {
            self.reset();
        }
        let origin = *self.origin.get_or_insert(start);
        let mut rest = samples;
        while !rest.is_empty() {
            let take = (self.until_frame.ceil() as usize).clamp(1, rest.len());
            let (chunk, tail) = rest.split_at(take);
            self.analyser.push_samples(chunk);
            self.pushed += take as u64;
            self.until_frame -= take as f64;
            rest = tail;
            if self.until_frame <= 0.0 {
                self.until_frame += self.sample_rate / FRAMES_PER_SECOND;
                let frame = self.analyser.frame();
                self.keep(origin + self.pushed as f64 / self.sample_rate, frame);
            }
        }
    }

    /// The item time just after the last sample pushed.
    fn next_time(&self) -> Option<f64> {
        Some(self.origin? + self.pushed as f64 / self.sample_rate)
    }

    /// The frame to draw when the item is at `time` seconds: the newest one made at or before
    /// it, unless that is more than 0.1 s older.
    pub fn frame_at(&self, time: f64) -> Option<&[u8; FRAME_BYTES]> {
        if !time.is_finite() {
            return None;
        }
        let after = self.frames.partition_point(|(t, _)| *t <= time);
        let (t, frame) = self.frames.get(after.checked_sub(1)?)?;
        (time - t <= MATCH_SECONDS).then_some(frame)
    }

    /// Drops frames made before `time`, once they can't be drawn again.
    pub fn drop_before(&mut self, time: f64) {
        while self.frames.front().is_some_and(|(t, _)| *t < time) {
            self.frames.pop_front();
        }
    }

    /// Forgets everything: a new item, or a seek the caller already knows about.
    pub fn reset(&mut self) {
        self.analyser = SpectrumAnalyser::new();
        self.origin = None;
        self.pushed = 0;
        self.until_frame = self.sample_rate / FRAMES_PER_SECOND;
        self.frames.clear();
    }

    /// How many frames are kept.
    pub fn len(&self) -> usize {
        self.frames.len()
    }

    /// Whether no frames are kept.
    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    fn keep(&mut self, time: f64, frame: [u8; FRAME_BYTES]) {
        if self.frames.back().is_some_and(|(t, _)| *t >= time) {
            return;
        }
        if self.frames.len() == self.max_frames {
            self.frames.pop_front();
        }
        self.frames.push_back((time, frame));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spectrum::BIN_COUNT;
    use std::f32::consts::TAU;

    const RATE: f64 = 48_000.0;

    fn tone(freq: f32, amplitude: f32, start: usize, len: usize) -> Vec<f32> {
        (start..start + len)
            .map(|n| (TAU * freq * n as f32 / RATE as f32).sin() * amplitude)
            .collect()
    }

    fn loudest(frame: &[u8; FRAME_BYTES]) -> u8 {
        frame[..BIN_COUNT].iter().copied().max().unwrap_or(0)
    }

    #[test]
    fn makes_sixty_frames_per_second_of_audio_however_it_is_split() {
        let samples = tone(937.5, 0.2, 0, 48_000);
        let mut whole = FrameTimeline::new(RATE);
        whole.push(&samples, 10.0);
        let mut pieces = FrameTimeline::new(RATE);
        let mut start = 10.0;
        for chunk in samples.chunks(333) {
            pieces.push(chunk, start);
            start += chunk.len() as f64 / RATE;
        }
        assert_eq!(whole.len(), 60);
        assert_eq!(pieces.len(), 60);
        for t in [10.02, 10.508, 10.99] {
            assert_eq!(whole.frame_at(t), pieces.frame_at(t), "at {t}");
        }
    }

    #[test]
    fn matches_the_spectrum_analyser_fed_frame_by_frame() {
        let samples = tone(937.5, 0.05, 0, 4_800);
        let mut timeline = FrameTimeline::new(RATE);
        timeline.push(&samples, 0.0);
        let mut analyser = SpectrumAnalyser::new();
        let mut last = None;
        for chunk in samples.chunks(800) {
            analyser.push_samples(chunk);
            last = Some(analyser.frame());
        }
        assert_eq!(timeline.frame_at(0.1), last.as_ref());
    }

    #[test]
    fn draws_the_frame_for_the_time_asked_not_the_newest() {
        // One second of silence, then a tone, all pushed long before it plays.
        let mut samples = vec![0.0; 48_000];
        samples.extend(tone(937.5, 0.2, 48_000, 48_000));
        let mut timeline = FrameTimeline::new(RATE);
        timeline.push(&samples, 0.0);
        assert_eq!(loudest(timeline.frame_at(0.5).unwrap()), 0);
        assert!(loudest(timeline.frame_at(1.5).unwrap()) > 100);
    }

    #[test]
    fn nothing_before_the_first_frame_or_past_a_gap() {
        let mut timeline = FrameTimeline::new(RATE);
        timeline.push(&tone(937.5, 0.2, 0, 4_800), 5.0);
        assert!(timeline.frame_at(4.9).is_none());
        assert!(timeline.frame_at(5.05).is_some());
        assert!(
            timeline.frame_at(5.19).is_some(),
            "within 0.1 s of the last frame"
        );
        assert!(
            timeline.frame_at(5.3).is_none(),
            "audio for 5.3 hasn't arrived"
        );
        assert!(timeline.frame_at(f64::NAN).is_none());
    }

    #[test]
    fn a_jump_in_time_starts_again() {
        let mut timeline = FrameTimeline::new(RATE);
        timeline.push(&tone(937.5, 0.2, 0, 48_000), 0.0);
        timeline.push(&tone(937.5, 0.2, 0, 4_800), 60.0);
        assert!(
            timeline.frame_at(0.5).is_none(),
            "frames before the seek are gone"
        );
        assert_eq!(timeline.len(), 6);
        // Smoothing restarted too: the first frame after the seek is quieter than steady.
        let first = loudest(timeline.frame_at(60.017).unwrap());
        let later = loudest(timeline.frame_at(60.1).unwrap());
        assert!(first < later, "{first} < {later}");
    }

    #[test]
    fn small_timing_jitter_is_not_a_seek() {
        let mut timeline = FrameTimeline::new(RATE);
        timeline.push(&tone(937.5, 0.2, 0, 4_800), 0.0);
        timeline.push(&tone(937.5, 0.2, 4_800, 4_800), 0.1 + 0.01);
        assert_eq!(timeline.len(), 12);
    }

    #[test]
    fn keeps_at_most_its_capacity_and_drops_old_frames_on_request() {
        let mut timeline = FrameTimeline::with_capacity(RATE, 30);
        timeline.push(&tone(937.5, 0.2, 0, 48_000), 0.0);
        assert_eq!(timeline.len(), 30);
        assert!(timeline.frame_at(0.4).is_none());
        assert!(timeline.frame_at(0.99).is_some());
        timeline.drop_before(0.9);
        assert!(timeline.len() < 30 && timeline.frame_at(0.89).is_none());
        timeline.reset();
        assert!(timeline.is_empty());
    }

    #[test]
    fn a_bad_sample_rate_or_start_is_ignored() {
        for rate in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            let mut timeline = FrameTimeline::new(rate);
            timeline.push(&[0.5; 4_800], 0.0);
            assert!(timeline.is_empty(), "rate {rate}");
        }
        let mut timeline = FrameTimeline::new(RATE);
        timeline.push(&[0.5; 4_800], f64::NAN);
        assert!(timeline.is_empty());
    }
}
