import type { VizFrameAudio } from "./frame";
import { computeAudioEnergy } from "./energy";

/** Frequency bytes in an analyser frame: fft size 256. */
export const ANALYSER_BIN_COUNT = 128;
/** Time-domain bytes in an analyser frame. */
export const ANALYSER_WAVEFORM_LENGTH = 256;
/**
 * One frame from `libs/analyser`: 128 frequency bytes (low band first), then
 * 256 time-domain bytes, as a Web Audio `AnalyserNode` gives them.
 */
export const ANALYSER_FRAME_BYTES =
  ANALYSER_BIN_COUNT + ANALYSER_WAVEFORM_LENGTH;

/**
 * The audio a draw module sees, from one analyser frame a host passed in.
 * Anything but a Uint8Array of exactly {@link ANALYSER_FRAME_BYTES} is
 * refused, so a malformed frame never reaches pack code. `null` is silence.
 */
export function analyserFrameAudio(
  frame: unknown,
  isPlaying: boolean,
): VizFrameAudio {
  if (frame === null) return silentAudio(isPlaying);
  if (!(frame instanceof Uint8Array) || frame.length !== ANALYSER_FRAME_BYTES) {
    throw new Error("analyser frame has the wrong shape");
  }
  const bins = frame.subarray(0, ANALYSER_BIN_COUNT);
  const frequencies = new Float32Array(ANALYSER_BIN_COUNT);
  for (let i = 0; i < ANALYSER_BIN_COUNT; i++) {
    frequencies[i] = (bins[i] ?? 0) / 255;
  }
  const waveform = new Float32Array(ANALYSER_WAVEFORM_LENGTH);
  for (let i = 0; i < ANALYSER_WAVEFORM_LENGTH; i++) {
    waveform[i] = ((frame[ANALYSER_BIN_COUNT + i] ?? 128) - 128) / 128;
  }
  return {
    frequencies,
    waveform,
    isPlaying: Boolean(isPlaying),
    ...computeAudioEnergy(bins),
  };
}

/** No sound: every bin zero and no waveform. */
export function silentAudio(isPlaying = false): VizFrameAudio {
  return {
    frequencies: new Float32Array(ANALYSER_BIN_COUNT),
    waveform: new Float32Array(0),
    isPlaying,
    overallEnergy: 0,
    bassEnergy: 0,
    midEnergy: 0,
    trebleEnergy: 0,
  };
}
