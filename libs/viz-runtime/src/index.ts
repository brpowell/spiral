/**
 * The visualizer runtime every Spiral client shares: the draw-module contract,
 * the Worker + OffscreenCanvas sandbox pack code runs in, and the policy for
 * restarting it. Hosts supply pack source through a loader and analyser
 * frames through `analyserFrameAudio`; nothing here talks to Tauri or a
 * native bridge.
 */

export * from "./frame";
export * from "./track";
export { computeAudioEnergy } from "./energy";
export {
  ANALYSER_BIN_COUNT,
  ANALYSER_FRAME_BYTES,
  ANALYSER_WAVEFORM_LENGTH,
  analyserFrameAudio,
  silentAudio,
} from "./analyserFrame";
export {
  HEALTHY_AFTER_MS,
  LIFETIME_RESTART_LIMIT,
  MAX_RESTART_BACKOFF_MS,
  RESTART_BACKOFF_MS,
  RESTART_LIMIT,
  VizRestartPolicy,
  type RestartDecision,
} from "./restartPolicy";
export {
  MAX_WORKER_ERROR_LENGTH,
  SandboxedVizRenderer,
  type SandboxedVizRendererOptions,
  type VizSourceLoader,
} from "./sandbox/SandboxedVizRenderer";
export { VIZ_WORKER_CSP } from "./sandbox/workerCsp";
export {
  MAX_VIZ_TRACK_IMAGE_EDGE,
  clampVizRenderSize,
} from "./sandbox/resourceBudgets";
