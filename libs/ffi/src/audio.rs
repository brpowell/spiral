//! Visualizer audio frames for a client that taps its player's audio.
//!
//! The app's audio tap hands over mono samples with the item time they play
//! at; the visualizer asks for the frame at the player's current time. See
//! `spiral_analyser::FrameTimeline` for why frames are keyed by time.

use std::sync::{Arc, Mutex, PoisonError};

use spiral_analyser::FrameTimeline;

/// Bytes in one frame: 128 frequency bytes, then 256 time-domain bytes.
#[uniffi::export]
pub fn analyser_frame_bytes() -> u32 {
    spiral_analyser::FRAME_BYTES as u32
}

/// Analysed frames for one player item, keyed by item time in seconds.
/// Safe to share: the tap pushes on its thread while the UI reads on its own.
#[derive(uniffi::Object)]
pub struct AudioFrameTimeline {
    timeline: Mutex<FrameTimeline>,
}

#[uniffi::export]
impl AudioFrameTimeline {
    /// A timeline for mono audio at `sample_rate` Hz.
    #[uniffi::constructor]
    pub fn new(sample_rate: f64) -> Arc<Self> {
        Arc::new(Self {
            timeline: Mutex::new(FrameTimeline::new(sample_rate)),
        })
    }

    /// Mono samples whose first one plays at `start` seconds into the item.
    /// A push that doesn't follow on from the last starts the analysis again.
    pub fn push(&self, samples: Vec<f32>, start: f64) {
        self.lock().push(&samples, start);
    }

    /// The frame to draw at `time` seconds, or nil when no audio for that time
    /// has been analysed (not yet tapped, or a gap).
    pub fn frame_at(&self, time: f64) -> Option<Vec<u8>> {
        self.lock().frame_at(time).map(|frame| frame.to_vec())
    }

    /// Drops frames before `time`, once playback has passed them.
    pub fn drop_before(&self, time: f64) {
        self.lock().drop_before(time);
    }

    /// Forgets every frame: a seek or a new item.
    pub fn reset(&self) {
        self.lock().reset();
    }

    /// Pauses analysis while no visualizer is on screen, or resumes it. Paused, pushes keep
    /// only the samples from just before the playhead on (see `drop_before`).
    pub fn set_analysing(&self, analysing: bool) {
        self.lock().set_analysing(analysing);
    }

    /// After a resume, analyses up to `max_frames` frames of the samples kept while paused,
    /// holding the lock only that long. Returns whether there is more to do.
    pub fn catch_up(&self, max_frames: u32) -> bool {
        self.lock().catch_up(max_frames as usize)
    }
}

impl AudioFrameTimeline {
    fn lock(&self) -> std::sync::MutexGuard<'_, FrameTimeline> {
        // A panic mid-push leaves at worst a stale frame; keep going.
        self.timeline.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What a frequency byte loses per analyser frame of silence: the analyser's
/// smoothing (0.8) shrinks a bin's magnitude by 0.8 a frame, which on its
/// −100…−30 dB byte scale is 20·log10(1/0.8) dB of 70.
const SILENCE_BYTES_PER_FRAME: f64 = 255.0 / 70.0 * 1.938_200_260_161_128;

/// Turns the frame timeline's answers into what a desktop analyser would give:
/// it never runs dry. Where the timeline has no frame (a new item before its
/// audio arrives, a seek, a gap), the last frame decays through silence as the
/// desktop's smoothing makes it, with a flat waveform, instead of nothing. A
/// visualizer that skips drawing on an empty waveform (Pulse) then never
/// flashes out between tracks.
#[derive(uniffi::Object)]
pub struct AnalyserFrameHold {
    state: Mutex<HoldState>,
}

struct HoldState {
    /// Frequency bins of the last frame given out, decayed as time passes.
    bins: [f64; spiral_analyser::BIN_COUNT],
    /// When the last frame was given out.
    at: Option<f64>,
}

#[uniffi::export]
impl AnalyserFrameHold {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(HoldState {
                bins: [0.0; spiral_analyser::BIN_COUNT],
                at: None,
            }),
        })
    }

    /// The frame to draw at `now` (seconds, any monotonic clock): `frame`
    /// when there is one, else the last one decayed by the time since. A
    /// frame of the wrong size counts as none.
    pub fn frame(&self, frame: Option<Vec<u8>>, now: f64) -> Vec<u8> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let elapsed = state.at.map_or(0.0, |at| (now - at).clamp(0.0, 1.0));
        state.at = Some(now);
        match frame {
            Some(frame) if frame.len() == spiral_analyser::FRAME_BYTES => {
                for (bin, byte) in state.bins.iter_mut().zip(&frame) {
                    *bin = f64::from(*byte);
                }
                frame
            }
            _ => {
                let fall = SILENCE_BYTES_PER_FRAME * elapsed * spiral_analyser::FRAMES_PER_SECOND;
                let mut out = vec![128u8; spiral_analyser::FRAME_BYTES];
                for (bin, byte) in state.bins.iter_mut().zip(out.iter_mut()) {
                    *bin = (*bin - fall).max(0.0);
                    *byte = *bin as u8;
                }
                out
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gap_decays_through_silence_with_a_flat_wave() {
        let hold = AnalyserFrameHold::new();
        // Before any audio: silence, with a full flat waveform.
        let first = hold.frame(None, 0.0);
        assert_eq!(first.len(), analyser_frame_bytes() as usize);
        assert!(first[..128].iter().all(|b| *b == 0));
        assert!(first[128..].iter().all(|b| *b == 128));

        let mut loud = vec![200u8; 128];
        loud.extend((0..256).map(|n| if n % 2 == 0 { 40u8 } else { 220 }));
        assert_eq!(hold.frame(Some(loud.clone()), 1.0), loud);

        // One frame of silence later: each bin falls as the desktop's smoothing makes it.
        let gap = hold.frame(None, 1.0 + 1.0 / 60.0);
        assert!(gap[..128].iter().all(|b| *b == 192), "{}", gap[0]);
        assert!(gap[128..].iter().all(|b| *b == 128));
        // It keeps falling, and stops at zero.
        let later = hold.frame(None, 1.25);
        assert!(later[0] < 192 && later[0] > 60, "{}", later[0]);
        assert!(hold.frame(None, 3.0)[..128].iter().all(|b| *b == 0));
        // Audio again replaces it at once; a malformed frame counts as none.
        assert_eq!(hold.frame(Some(loud.clone()), 3.1), loud);
        assert_eq!(hold.frame(Some(vec![1, 2, 3]), 3.1).len(), loud.len());
    }

    #[test]
    fn the_decay_matches_the_analysers_own() {
        // A loud tone, then silence pushed through the real analyser: one
        // frame of silence costs each bin what the hold takes off.
        let mut analyser = spiral_analyser::SpectrumAnalyser::new();
        let tone: Vec<f32> = (0..256).map(|n| (n as f32 * 0.3).sin() * 0.5).collect();
        let mut loud = [0u8; 384];
        for _ in 0..60 {
            analyser.push_samples(&tone);
            loud = analyser.frame();
        }
        analyser.push_silence();
        let quiet = analyser.frame();
        let hold = AnalyserFrameHold::new();
        hold.frame(Some(loud.to_vec()), 0.0);
        let held = hold.frame(None, 1.0 / 60.0);
        let mut compared = 0;
        // A 255 byte is clamped, so it hides how loud the bin was.
        for k in 0..128 {
            if loud[k] > 20 && loud[k] < 255 && quiet[k] > 0 {
                assert!(
                    (i32::from(held[k]) - i32::from(quiet[k])).abs() <= 1,
                    "bin {k}: {} vs {}",
                    held[k],
                    quiet[k]
                );
                compared += 1;
            }
        }
        assert!(compared > 10, "only {compared} bins compared");
    }

    #[test]
    fn frames_come_back_by_time() {
        let timeline = AudioFrameTimeline::new(48_000.0);
        let tone: Vec<f32> = (0..48_000)
            .map(|n| (n as f32 * 937.5 * std::f32::consts::TAU / 48_000.0).sin() * 0.2)
            .collect();
        timeline.push(tone, 3.0);
        assert!(timeline.frame_at(2.0).is_none());
        let frame = timeline.frame_at(3.5).expect("a frame");
        assert_eq!(frame.len(), analyser_frame_bytes() as usize);
        assert!(frame[..128].iter().any(|b| *b > 100));
        timeline.drop_before(3.9);
        assert!(timeline.frame_at(3.5).is_none());
        timeline.reset();
        assert!(timeline.frame_at(3.95).is_none());
    }
}
