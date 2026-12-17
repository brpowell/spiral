/**
 * Author-facing contract for pack-shipped visualizer draw modules. The types
 * live in `@spiral/viz-runtime`; this file adds the desktop's frame builder.
 */

import type { VizFrame } from "@spiral/viz-runtime";
import type { VisualizerContext } from "./types";

export type {
  VizCanvasContext,
  VizFrame,
  VizFrameAudio,
  VizFrameFlags,
  VizFrameSize,
  VizFrameTheme,
  VizFrameTime,
  VizFrameTrack,
  VizFrameTrackArtist,
  VizRendererEngine,
  VizRendererInstance,
  VizRendererModule,
  VizWebGLCreateApi,
  VizWebGLRendererInstance,
  VizWebGLRendererModule,
} from "@spiral/viz-runtime";
export { isSafeVizEntry } from "@spiral/viz-runtime";

function binsToWaveform(bins: readonly number[]): Float32Array {
  const out = new Float32Array(bins.length);
  for (let i = 0; i < bins.length; i++) {
    out[i] = ((bins[i] ?? 0) / 255) * 2 - 1;
  }
  return out;
}

function byteTimeDomainToWaveform(data: Uint8Array<ArrayBuffer>): Float32Array {
  const out = new Float32Array(data.length);
  for (let i = 0; i < data.length; i++) {
    out[i] = ((data[i] ?? 128) - 128) / 128;
  }
  return out;
}

export function buildVizFrame(args: {
  context: VisualizerContext;
  remoteWaveform: number[] | null;
  timeDomainData: Uint8Array<ArrayBuffer> | null;
  elapsedMs: number;
  deltaMs: number;
  width: number;
  height: number;
}): VizFrame {
  const {
    context,
    remoteWaveform,
    timeDomainData,
    elapsedMs,
    deltaMs,
    width,
    height,
  } = args;
  const bins = context.audio.bins;
  const frequencies = new Float32Array(bins.length);
  for (let i = 0; i < bins.length; i++) {
    frequencies[i] = (bins[i] ?? 0) / 255;
  }

  let waveform: Float32Array;
  if (remoteWaveform && remoteWaveform.length > 0) {
    waveform = Float32Array.from(remoteWaveform);
  } else if (timeDomainData && timeDomainData.length > 0) {
    waveform = byteTimeDomainToWaveform(timeDomainData);
  } else if (bins.length > 0 && context.audio.isPlaying) {
    waveform = binsToWaveform(bins);
  } else {
    waveform = new Float32Array(0);
  }

  return {
    audio: {
      frequencies,
      waveform,
      isPlaying: context.audio.isPlaying,
      overallEnergy: context.audio.overallEnergy,
      bassEnergy: context.audio.bassEnergy,
      midEnergy: context.audio.midEnergy,
      trebleEnergy: context.audio.trebleEnergy,
    },
    time: { elapsedMs, deltaMs },
    size: { width, height, dpr: context.size.dpr },
    theme: context.theme,
    flags: context.flags,
    trackMetadata: context.trackMetadata,
  };
}
