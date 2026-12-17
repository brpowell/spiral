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
}

impl AudioFrameTimeline {
    fn lock(&self) -> std::sync::MutexGuard<'_, FrameTimeline> {
        // A panic mid-push leaves at worst a stale frame; keep going.
        self.timeline.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
