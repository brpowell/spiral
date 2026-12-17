//! The visualizer tap: the audio callback pushes mono samples into a ring, and
//! this thread turns them into frames with the shared `spiral_analyser`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rtrb::Consumer;
use spiral_analyser::SpectrumAnalyser;
pub use spiral_analyser::FRAME_BYTES;

/// ~60 frames per second, like the animation loop that consumes them.
const FRAME_INTERVAL: Duration = Duration::from_millis(16);
/// Samples the tap ring holds; ~170 ms at 48 kHz covers a stalled analyser thread.
pub const TAP_RING_SAMPLES: usize = 8192;

/// Background thread that turns tapped samples into frames for `sink`.
pub struct AnalyserTask {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl AnalyserTask {
    /// `sink` receives each changed frame; returning `false` ends the task
    /// (the receiver went away).
    pub fn spawn(
        mut tap: Consumer<f32>,
        mut sink: impl FnMut(&[u8; FRAME_BYTES]) -> bool + Send + 'static,
    ) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let handle = thread::Builder::new()
            .name("native-audio-analyser".into())
            .spawn(move || {
                let mut analyser = SpectrumAnalyser::new();
                let mut scratch: Vec<f32> = Vec::with_capacity(TAP_RING_SAMPLES);
                let mut last: Option<[u8; FRAME_BYTES]> = None;
                while !thread_stop.load(Ordering::Relaxed) {
                    let tick = Instant::now();
                    scratch.clear();
                    while let Ok(sample) = tap.pop() {
                        scratch.push(sample);
                    }
                    if scratch.is_empty() {
                        // No stream is running: the signal is silence, and the
                        // smoothing lets the spectrum decay instead of freezing.
                        analyser.push_silence();
                    } else {
                        analyser.push_samples(&scratch);
                    }
                    let frame = analyser.frame();
                    if last.as_ref() != Some(&frame) {
                        if !sink(&frame) {
                            return;
                        }
                        last = Some(frame);
                    }
                    if let Some(rest) = FRAME_INTERVAL.checked_sub(tick.elapsed()) {
                        thread::sleep(rest);
                    }
                }
            })
            .ok();
        Self { stop, handle }
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for AnalyserTask {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rtrb::RingBuffer;
    use spiral_analyser::BIN_COUNT;
    use std::f32::consts::TAU;
    use std::sync::mpsc;

    fn sine(freq: f32, rate: f32, amplitude: f32, frames: usize) -> Vec<f32> {
        (0..frames)
            .map(|n| (TAU * freq * n as f32 / rate).sin() * amplitude)
            .collect()
    }

    #[test]
    fn task_delivers_only_changed_frames_and_stops() {
        let (mut producer, consumer) = RingBuffer::new(TAP_RING_SAMPLES);
        let (tx, rx) = mpsc::channel();
        let mut task = AnalyserTask::spawn(consumer, move |frame| tx.send(frame.to_vec()).is_ok());

        for sample in sine(937.5, 48_000.0, 0.2, 2048) {
            producer.push(sample).unwrap();
        }
        // The first frame may be the initial silent one; wait for the tone.
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut heard = false;
        while Instant::now() < deadline && !heard {
            let frame = rx.recv_timeout(Duration::from_secs(1)).expect("a frame");
            assert_eq!(frame.len(), FRAME_BYTES);
            heard = frame[..BIN_COUNT].iter().any(|b| *b > 0);
        }
        assert!(heard, "the tone reached the sink");

        // With no more input the spectrum decays to zero, then frames stop.
        let mut quiet = false;
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            match rx.recv_timeout(Duration::from_millis(300)) {
                Ok(f) => quiet = f[..BIN_COUNT].iter().all(|b| *b == 0),
                Err(_) => break,
            }
        }
        assert!(quiet, "decayed to silence");
        assert!(
            rx.recv_timeout(Duration::from_millis(200)).is_err(),
            "no frames while the output is unchanged"
        );
        task.stop();
    }

    #[test]
    fn task_ends_when_the_receiver_goes_away() {
        let (_producer, consumer) = RingBuffer::<f32>::new(TAP_RING_SAMPLES);
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = Arc::clone(&calls);
        let mut task = AnalyserTask::spawn(consumer, move |_| {
            counted.fetch_add(1, Ordering::SeqCst);
            false
        });
        // Silence never changes from the initial frame, so feed the first one through
        // by waiting for the thread to exit on its own.
        thread::sleep(Duration::from_millis(100));
        task.stop();
        assert!(calls.load(Ordering::SeqCst) <= 1);
    }
}
