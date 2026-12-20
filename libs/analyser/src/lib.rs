//! The audio analysis behind Spiral's visualizers, shared by every client.
//!
//! [`SpectrumAnalyser`] reproduces what the webview's `AnalyserNode` returned (fft size 256,
//! smoothing 0.8, −100…−30 dB), so visualizers read the same bytes everywhere.
//! [`FrameTimeline`] runs it over audio as it is decoded and keys each frame by its time in the
//! track, for clients whose audio is decoded well ahead of what is heard.

mod spectrum;
mod timeline;

pub use spectrum::{SpectrumAnalyser, BIN_COUNT, FFT_SIZE, FRAME_BYTES};
pub use timeline::{FrameTimeline, FRAMES_PER_SECOND};
