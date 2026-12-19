import { useEffect, useState } from "react";
import { vizMediaLayerUrl } from "@/lib/presentation/assets";
import {
  DEFAULT_THEME_ID,
  findThemeById,
  OBSIDIAN_DEFAULT_TOKENS,
  resolveThemeTokens,
} from "@/lib/theme/theme";
import { getLiveThemePreview } from "@/lib/theme/themeBridge";
import type { Visualizer } from "@/components/visualizer/types";
import { SandboxedVizRenderer } from "@spiral/viz-runtime";
import { desktopSandboxHost } from "@/components/visualizer/sandboxHost";
import {
  resolveLayout,
  type VizSceneLayer,
} from "@/components/visualizer/scene/types";
import {
  EMPTY_VIZ_TRACK,
  withPreviewTrackIdentity,
} from "@/components/visualizer/vizTrack";
import {
  isSafeVizEntry,
  type VizFrame,
  type VizRendererEngine,
} from "@/components/visualizer/vizRendererApi";
import { useThemeStore } from "@/store/useThemeStore";
import { useVisualizerStore } from "@/store/useVisualizerStore";
import {
  useThemePalette,
  useVisualizerPalette,
} from "@/components/visualizer/context";
import {
  generateDemoVisualizerFrame,
  VIZ_CARD_DEMO_SNAPSHOT_MS,
} from "./vizCardPreviewAudio";

const VIZ_CARD_SNAPSHOT_WIDTH = 320;
const VIZ_CARD_SNAPSHOT_HEIGHT = 200;

type SnapshotResult =
  { src: string; status: "ready" } | { src: null; status: "error" };

const cache = new Map<string, string>();
const inflight = new Map<string, Promise<SnapshotResult>>();
const waiters: Array<() => void> = [];
let running = 0;

/** Each snapshot spins up a worker per layer, so a few at once is the sweet spot. */
const MAX_CONCURRENT_SNAPSHOTS = 3;

function layerSandboxEngine(
  kind: VizSceneLayer["kind"],
): VizRendererEngine | null {
  if (kind === "canvas") return "canvas2d";
  if (kind === "webgl") return "webgl";
  return null;
}

/**
 * Active theme's tokens, read from the theme store rather than computed CSS:
 * a theme switch animates the CSS variables, so reading them right after the
 * switch returns the old (or half-blended) colours.
 */
function snapshotThemeTokens(): Record<string, string> {
  const { themes, activeThemeId } = useThemeStore.getState();
  const preview = getLiveThemePreview();
  const theme =
    preview && preview.id === activeThemeId
      ? preview
      : (findThemeById(themes, activeThemeId) ??
        findThemeById(themes, DEFAULT_THEME_ID) ??
        themes[0]);
  const tokens = theme
    ? resolveThemeTokens(theme)
    : { ...OBSIDIAN_DEFAULT_TOKENS };
  return Object.fromEntries(
    Object.entries(tokens).filter(
      (entry): entry is [string, string] => entry[1] !== undefined,
    ),
  );
}

/** Snapshots bake in the accent tint and palette, so they are cached per pair. */
function snapshotCacheKey(
  visualizerId: string,
  palette: readonly string[],
): string {
  const { activeThemeId } = useThemeStore.getState();
  return `${visualizerId}|${activeThemeId}|${snapshotThemeTokens()["color-accent"]}|${palette.join(",")}`;
}

function buildSnapshotFrame(
  width: number,
  height: number,
  dpr: number,
  palette: readonly string[],
): VizFrame {
  const demo = generateDemoVisualizerFrame(VIZ_CARD_DEMO_SNAPSHOT_MS);
  const frequencies = new Float32Array(demo.bins.length);
  for (let i = 0; i < demo.bins.length; i++) {
    frequencies[i] = (demo.bins[i] ?? 0) / 255;
  }
  return {
    audio: {
      frequencies,
      waveform: Float32Array.from(demo.waveform),
      isPlaying: true,
      overallEnergy: demo.overallEnergy,
      bassEnergy: demo.bassEnergy,
      midEnergy: demo.midEnergy,
      trebleEnergy: demo.trebleEnergy,
    },
    time: { elapsedMs: VIZ_CARD_DEMO_SNAPSHOT_MS, deltaMs: 16 },
    size: { width, height, dpr },
    theme: {
      name: "Obsidian",
      tokens: snapshotThemeTokens(),
    },
    flags: { reducedMotion: false },
    trackMetadata: withPreviewTrackIdentity({
      ...EMPTY_VIZ_TRACK,
      artColors: [...palette],
    }),
  };
}

function canvasToObjectUrl(canvas: HTMLCanvasElement): Promise<string> {
  return new Promise((resolve, reject) => {
    canvas.toBlob((blob) => {
      if (!blob) {
        reject(new Error("failed to encode snapshot"));
        return;
      }
      resolve(URL.createObjectURL(blob));
    }, "image/png");
  });
}

async function renderSandboxLayers(
  visualizerId: string,
  layers: VizSceneLayer[],
  width: number,
  height: number,
  dpr: number,
  palette: readonly string[],
): Promise<HTMLCanvasElement> {
  const composite = document.createElement("canvas");
  composite.width = Math.max(1, Math.floor(width * dpr));
  composite.height = Math.max(1, Math.floor(height * dpr));
  const ctx = composite.getContext("2d");
  if (!ctx) throw new Error("2d context unavailable");

  ctx.fillStyle = "#000000";
  ctx.fillRect(0, 0, composite.width, composite.height);

  for (const layer of layers) {
    const engine = layerSandboxEngine(layer.kind);
    if (!engine || !isSafeVizEntry(layer.entry)) continue;

    const rect = resolveLayout(layer.layout, width, height);
    if (rect.w <= 0 || rect.h <= 0) continue;

    const layerCanvas = document.createElement("canvas");
    const sandbox = await SandboxedVizRenderer.create({
      ...desktopSandboxHost(),
      canvas: layerCanvas,
      visualizerId,
      entry: layer.entry,
      engine,
      width: rect.w,
      height: rect.h,
      dpr,
    });

    try {
      // Fresh frame each layer — typed arrays are transferred to the worker.
      const frame = buildSnapshotFrame(rect.w, rect.h, dpr, palette);
      await sandbox.postFrameAndWait(frame);
      ctx.drawImage(
        layerCanvas,
        rect.x * dpr,
        rect.y * dpr,
        rect.w * dpr,
        rect.h * dpr,
      );
    } finally {
      sandbox.dispose();
    }
  }

  return composite;
}

async function snapshotFromVisualizer(
  visualizer: Visualizer,
  palette: readonly string[],
): Promise<string> {
  const layers = visualizer.children;
  const sandboxLayers = layers.filter((layer) =>
    layerSandboxEngine(layer.kind),
  );

  if (sandboxLayers.length > 0) {
    const canvas = await renderSandboxLayers(
      visualizer.id,
      sandboxLayers,
      VIZ_CARD_SNAPSHOT_WIDTH,
      VIZ_CARD_SNAPSHOT_HEIGHT,
      1,
      palette,
    );
    return canvasToObjectUrl(canvas);
  }

  const packDir = visualizer.packDir;
  if (packDir) {
    for (const layer of layers) {
      const url = vizMediaLayerUrl(packDir, layer);
      if (url) return url;
    }
  }

  throw new Error(`no snapshotable layers for ${visualizer.id}`);
}

function pumpQueue(): void {
  while (running < MAX_CONCURRENT_SNAPSHOTS) {
    const next = waiters.shift();
    if (!next) return;
    running++;
    void Promise.resolve()
      .then(next)
      .catch(() => {
        // Rejection is forwarded to the enqueue() caller.
      })
      .finally(() => {
        running--;
        pumpQueue();
      });
  }
}

function enqueue<T>(task: () => Promise<T>): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    waiters.push(() => task().then(resolve, reject));
    pumpQueue();
  });
}

/**
 * Capture one demo frame of a visualizer (serialised). Cached for the window
 * lifetime. Does not revoke URLs — Appearance window is short-lived relative
 * to main, and cards remount often enough that cache hits matter more.
 */
function requestVizCardSnapshot(
  visualizerId: string,
  load: (id: string) => Promise<Visualizer>,
  palette: readonly string[],
): Promise<SnapshotResult> {
  const key = snapshotCacheKey(visualizerId, palette);
  const cached = cache.get(key);
  if (cached) return Promise.resolve({ src: cached, status: "ready" });

  const existing = inflight.get(key);
  if (existing) return existing;

  const promise = enqueue(async (): Promise<SnapshotResult> => {
    try {
      const visualizer = await load(visualizerId);
      const src = await snapshotFromVisualizer(visualizer, palette);
      cache.set(key, src);
      return { src, status: "ready" };
    } catch (err) {
      console.error(`[viz-card-snapshot] failed for ${visualizerId}`, err);
      return { src: null, status: "error" };
    } finally {
      inflight.delete(key);
    }
  });

  inflight.set(key, promise);
  return promise;
}

export function useVizCardSnapshot(
  visualizerId: string,
  options?: { themed?: boolean },
): string | null {
  const getVisualizer = useVisualizerStore((s) => s.getVisualizer);
  // Current track's cover colors, or Spiral's default when it has none.
  const trackPalette = useVisualizerPalette();
  const themePalette = useThemePalette();
  // `themed` ignores the loaded track so the theme shows through.
  const palette = options?.themed ? themePalette : trackPalette;
  // Re-key when the theme changes; the key itself reads the store.
  useThemeStore((s) => s.activeThemeId);
  const cacheKey = visualizerId ? snapshotCacheKey(visualizerId, palette) : "";
  const [src, setSrc] = useState<string | null>(() =>
    cacheKey ? (cache.get(cacheKey) ?? null) : null,
  );

  useEffect(() => {
    if (!visualizerId) {
      setSrc(null);
      return;
    }

    let cancelled = false;
    const cached = cache.get(cacheKey);
    if (cached) {
      setSrc(cached);
      return;
    }

    setSrc(null);
    void requestVizCardSnapshot(visualizerId, getVisualizer, palette).then(
      (result) => {
        if (cancelled) return;
        setSrc(result.src);
      },
    );

    return () => {
      cancelled = true;
    };
  }, [visualizerId, cacheKey, getVisualizer, palette]);

  return src;
}

/**
 * Render every visualizer's card snapshot in the background as soon as the
 * Studio window has its list, so the Visualizers section opens with its
 * previews ready instead of popping in one by one. Walks the list one pack at
 * a time, so a card the user actually opens never waits behind more than one
 * prewarm task.
 */
export function useVizCardSnapshotPrewarm(): void {
  const visualizers = useVisualizerStore((s) => s.visualizers);
  const getVisualizer = useVisualizerStore((s) => s.getVisualizer);
  const palette = useVisualizerPalette();
  useThemeStore((s) => s.activeThemeId);

  useEffect(() => {
    let cancelled = false;
    const pending = visualizers.filter((pack) => !pack.previewPath);

    const next = (): void => {
      if (cancelled) return;
      const pack = pending.shift();
      if (!pack) return;
      void requestVizCardSnapshot(pack.id, getVisualizer, palette).then(next);
    };

    // Let the window's first paint and data loads finish first.
    const idle = window.setTimeout(next, 150);
    return () => {
      cancelled = true;
      window.clearTimeout(idle);
    };
  }, [visualizers, getVisualizer, palette]);
}
