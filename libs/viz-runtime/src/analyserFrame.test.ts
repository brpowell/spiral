import { describe, expect, it } from "vitest";
import {
  ANALYSER_BIN_COUNT,
  ANALYSER_FRAME_BYTES,
  analyserFrameAudio,
  silentAudio,
} from "./analyserFrame";

describe("analyserFrameAudio", () => {
  it("scales frequency and waveform bytes like the desktop analyser", () => {
    const frame = new Uint8Array(ANALYSER_FRAME_BYTES).fill(128);
    frame.fill(0, 0, ANALYSER_BIN_COUNT);
    frame[0] = 255;
    frame[ANALYSER_BIN_COUNT] = 255;
    frame[ANALYSER_BIN_COUNT + 1] = 0;
    const audio = analyserFrameAudio(frame, true);
    expect(audio.frequencies).toHaveLength(128);
    expect(audio.frequencies[0]).toBe(1);
    expect(audio.frequencies[1]).toBe(0);
    expect(audio.waveform).toHaveLength(256);
    expect(audio.waveform[0]).toBeCloseTo(127 / 128);
    expect(audio.waveform[1]).toBe(-1);
    expect(audio.waveform[2]).toBe(0);
    expect(audio.isPlaying).toBe(true);
    expect(audio.bassEnergy).toBeGreaterThan(0);
    expect(audio.trebleEnergy).toBe(0);
  });

  it("refuses anything but a frame of the right size", () => {
    for (const bad of [
      new Uint8Array(ANALYSER_FRAME_BYTES - 1),
      new Uint8Array(ANALYSER_FRAME_BYTES + 1),
      new Float32Array(ANALYSER_FRAME_BYTES),
      Array.from({ length: ANALYSER_FRAME_BYTES }, () => 0),
      "frame",
      undefined,
      { length: ANALYSER_FRAME_BYTES },
    ]) {
      expect(() => analyserFrameAudio(bad, true)).toThrow(/wrong shape/);
    }
  });

  it("treats null as silence", () => {
    expect(analyserFrameAudio(null, false)).toEqual(silentAudio(false));
  });
});
