# spiral-analyser

The audio analysis behind Spiral's visualizers, shared by every client. It reproduces what the
webview's `AnalyserNode` returned (fft size 256, smoothing 0.8, −100…−30 dB), so visualizers read
the same bytes on every device.

A frame is `FRAME_BYTES` bytes: 128 frequency bytes, low band first, then 256 time-domain bytes.

- `SpectrumAnalyser` turns the newest samples into a frame. The desktop feeds it from its own
  mixer about 60 times a second.
- `FrameTimeline` analyses audio as it is decoded and keys each frame by the time in the track it
  belongs to. A client whose audio is decoded well ahead of what is heard draws
  `frame_at(playback time)`. On iOS the audio tap runs about 190 ms ahead on the speaker, and
  over AirPlay up to two minutes ahead in bursts, so the newest samples are the wrong ones to
  draw.
