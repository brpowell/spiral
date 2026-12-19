/**
 * The visualizer runtime as the iOS app runs it: `libs/viz-runtime` plus the
 * page glue, the page's only script. The app drives it through
 * `callAsyncJavaScript`. Pack code runs in the sandbox's worker and can't
 * reach the page.
 *
 * It runs in the page's world, not an isolated WKContentWorld: WebKit doesn't
 * apply a worker's CSP header to a worker started from an isolated world
 * (`VizStageTests` shows it), and that CSP is the sandbox's first line.
 *
 * The app talks to it through `spiralViz` and hears back on one message
 * handler, `vizStatus`, which the app treats as untrusted.
 */
import {
  EMPTY_VIZ_TRACK,
  SandboxedVizRenderer,
  VizRestartPolicy,
  analyserFrameAudio,
  silentAudio,
  type VizFrame,
  type VizFrameAudio,
  type VizRendererEngine,
} from "@spiral/viz-runtime";

type LayerKind = "canvas" | "webgl" | "image" | "video";

/** One layer as the app sends it, already checked by `visualizer_layers`. */
interface LayerSpec {
  kind: LayerKind;
  x: number;
  y: number;
  width: number;
  height: number;
  opacity: number;
  scale: number;
  translateX: number;
  translateY: number;
  rotation: number;
  blend: string | null;
  loops: boolean;
  /** Script layers: the entry module's text, read by the app from its cache. */
  source?: string;
  /** Media layers: the file's hash; the scheme serves it at `media/<sha256>`. */
  sha256?: string;
}

interface SceneSpec {
  visualizerId: string;
  layers: LayerSpec[];
  theme: { name: string; tokens: Record<string, string> };
  reducedMotion: boolean;
  track: {
    id: string | null;
    title: string;
    album: string | null;
    artists: string[];
    artColors: string[];
  };
}

type Status =
  | { type: "drawing"; layer: number }
  | { type: "restarting"; layer: number; reason: string }
  | { type: "failed"; layer: number; reason: string };

function report(status: Status): void {
  const handlers = (
    globalThis as unknown as {
      webkit?: {
        messageHandlers?: Record<string, { postMessage(m: unknown): void }>;
      };
    }
  ).webkit?.messageHandlers;
  handlers?.vizStatus?.postMessage(status);
}

/**
 * WebKit on iOS rasterizes 2D canvas on the CPU, so every pixel costs: 2 per
 * point takes a third less energy than the 2.5 the runtime allows (iPhone 16
 * Pro, Pulse). WebGL draws on the GPU and keeps the screen's ratio.
 */
const CANVAS_MAX_DPR = 2;

function layerDpr(engine: VizRendererEngine, screenDpr: number): number {
  return engine === "canvas2d"
    ? Math.min(screenDpr, CANVAS_MAX_DPR)
    : screenDpr;
}

const ENGINES: Record<string, VizRendererEngine> = {
  canvas: "canvas2d",
  webgl: "webgl",
};

class ScriptLayer {
  private renderer: SandboxedVizRenderer | null = null;
  private abort: AbortController | null = null;
  private readonly policy = new VizRestartPolicy();
  private stopped = false;
  private restartTimer: ReturnType<typeof setTimeout> | null = null;

  constructor(
    private readonly index: number,
    private readonly canvas: HTMLCanvasElement,
    private readonly visualizerId: string,
    private readonly engine: VizRendererEngine,
    private readonly source: string,
  ) {}

  start(): void {
    if (this.stopped) return;
    this.abort = new AbortController();
    const box = this.canvas.getBoundingClientRect();
    SandboxedVizRenderer.create({
      canvas: this.canvas,
      visualizerId: this.visualizerId,
      entry: `layer-${this.index}.js`,
      loadSource: async () => this.source,
      engine: this.engine,
      width: box.width,
      height: box.height,
      dpr: this.dpr,
      signal: this.abort.signal,
      onFirstFrame: () => {
        this.policy.started(Date.now());
        report({ type: "drawing", layer: this.index });
      },
      onFrame: () => this.policy.drew(Date.now()),
      onTerminated: (reason) => this.failed(reason),
    }).then(
      (renderer) => {
        if (this.stopped) renderer.dispose();
        else this.renderer = renderer;
      },
      (err: unknown) => {
        if (this.stopped) return;
        this.failed(err instanceof Error ? err.message : String(err));
      },
    );
  }

  private failed(reason: string): void {
    this.renderer = null;
    if (this.stopped) return;
    const decision = this.policy.failed(Date.now());
    if (decision.action === "give-up") {
      report({ type: "failed", layer: this.index, reason });
      return;
    }
    report({ type: "restarting", layer: this.index, reason });
    this.restartTimer = setTimeout(() => {
      this.restartTimer = null;
      this.start();
    }, decision.delayMs);
  }

  get dpr(): number {
    return layerDpr(this.engine, devicePixelRatio);
  }

  post(frame: VizFrame): void {
    if (!this.renderer?.ready) return;
    this.renderer.postFrame(frame);
  }

  resize(): void {
    const box = this.canvas.getBoundingClientRect();
    this.renderer?.resize(box.width, box.height, this.dpr);
  }

  stop(): void {
    this.stopped = true;
    if (this.restartTimer !== null) clearTimeout(this.restartTimer);
    this.abort?.abort();
    this.renderer?.dispose();
    this.renderer = null;
  }
}

let scene: SceneSpec | null = null;
let layers: ScriptLayer[] = [];
let startedAt = 0;
let lastFrameAt = 0;

function stage(): HTMLElement {
  const el = document.getElementById("stage");
  if (!el) throw new Error("no stage");
  return el;
}

function placeLayer(el: HTMLElement, layer: LayerSpec): void {
  el.className = "layer";
  el.style.left = `${layer.x * 100}%`;
  el.style.top = `${layer.y * 100}%`;
  el.style.width = `${layer.width * 100}%`;
  el.style.height = `${layer.height * 100}%`;
  el.style.opacity = String(layer.opacity);
  el.style.transform = `translate(${layer.translateX}px, ${layer.translateY}px) scale(${layer.scale}) rotate(${layer.rotation}deg)`;
  if (layer.blend) el.style.mixBlendMode = layer.blend;
}

function stop(): void {
  for (const layer of layers) layer.stop();
  layers = [];
  scene = null;
  stage().replaceChildren();
}

function start(spec: SceneSpec): void {
  stop();
  scene = spec;
  startedAt = performance.now();
  lastFrameAt = 0;
  const root = stage();
  spec.layers.forEach((layer, index) => {
    const box = document.createElement("div");
    placeLayer(box, layer);
    root.append(box);
    const engine = ENGINES[layer.kind];
    if (engine && typeof layer.source === "string") {
      const canvas = document.createElement("canvas");
      box.append(canvas);
      const script = new ScriptLayer(
        index,
        canvas,
        spec.visualizerId,
        engine,
        layer.source,
      );
      layers.push(script);
      script.start();
    } else if (layer.sha256 && /^[0-9a-f]{64}$/.test(layer.sha256)) {
      const url = `media/${layer.sha256}`;
      if (layer.kind === "video") {
        const video = document.createElement("video");
        Object.assign(video, {
          src: url,
          autoplay: true,
          muted: true,
          playsInline: true,
          loop: layer.loops,
        });
        box.append(video);
      } else {
        const image = document.createElement("img");
        image.src = url;
        image.alt = "";
        box.append(image);
      }
    }
  });
}

function frame(bytes: unknown, isPlaying: boolean): void {
  if (!scene) return;
  let audio: VizFrameAudio;
  try {
    audio =
      bytes === null
        ? silentAudio(Boolean(isPlaying))
        : analyserFrameAudio(
            Array.isArray(bytes) ? Uint8Array.from(bytes) : bytes,
            Boolean(isPlaying),
          );
  } catch {
    audio = silentAudio(Boolean(isPlaying));
  }
  const now = performance.now();
  const deltaMs = lastFrameAt ? Math.min(64, now - lastFrameAt) : 0;
  lastFrameAt = now;
  const box = stage().getBoundingClientRect();
  for (const layer of layers) {
    // Each layer gets its own frame: the audio arrays are transferred.
    layer.post({
      audio: {
        ...audio,
        frequencies: audio.frequencies.slice(),
        waveform: audio.waveform.slice(),
      },
      time: { elapsedMs: now - startedAt, deltaMs },
      size: { width: box.width, height: box.height, dpr: layer.dpr },
      theme: scene.theme,
      flags: { reducedMotion: scene.reducedMotion },
      trackMetadata: {
        ...EMPTY_VIZ_TRACK,
        id: scene.track.id,
        title: scene.track.title,
        album: scene.track.album,
        artists: scene.track.artists.map((name) => ({ name, portrait: null })),
        artColors: scene.track.artColors,
      },
    });
  }
}

/** A new track: the layers keep running and see it in their next frame. */
function track(next: SceneSpec["track"]): void {
  if (scene) scene = { ...scene, track: next };
}

function resize(): void {
  for (const layer of layers) layer.resize();
}

const api = { start, frame, track, resize, stop };
Object.defineProperty(globalThis, "spiralViz", { value: Object.freeze(api) });
