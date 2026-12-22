import {
  ACESFilmicToneMapping,
  Color,
  MathUtils,
  Mesh,
  PerspectiveCamera,
  Scene,
  Shape,
  SRGBColorSpace,
  WebGLRenderer,
  type BufferGeometry,
  type Group,
  type Material,
} from "three";
import "./turntable.css";

/** How an object sits, in radians. */
export interface Pose {
  yaw: number;
  pitch: number;
}

/** Dragging spins it all the way round, but tips it only this far. */
const MAX_PITCH = 0.45;
const RADIANS_PER_PIXEL = 0.01;
/** How fast it follows; higher is snappier. */
const FOLLOW = 9;
/** Wide, so near edges loom as it turns. */
const FIELD_OF_VIEW = 40;
/** Room around it to turn in, as a multiple of its size. */
const ROOM = 1.13;

type Materials = Record<string, Material>;

/** A canvas with its context and materials, whose shaders outlast one scene. */
export interface Stage<M extends Materials> {
  canvas: HTMLCanvasElement;
  renderer: WebGLRenderer;
  materials: M;
}

/**
 * Hands out stages, and keeps the last one returned for the next scene. Making
 * one takes a WebGL context and compiles shaders, and WebKit is slow to free
 * what it held.
 */
export function createStagePool<M extends Materials>(
  createMaterials: () => M,
  disposeMaterials: (materials: M) => void,
) {
  let spare: Stage<M> | null = null;

  const disposeStage = ({ renderer, materials }: Stage<M>) => {
    disposeMaterials(materials);
    for (const material of Object.values(materials)) material.dispose();
    renderer.dispose();
    renderer.forceContextLoss();
  };

  return {
    /** Null where WebGL 2 isn't available. */
    take(): Stage<M> | null {
      const kept = spare;
      spare = null;
      if (kept && !kept.renderer.getContext().isContextLost()) return kept;
      if (kept) disposeStage(kept);

      const canvas = document.createElement("canvas");
      canvas.className = "turntable__canvas";
      const context = canvas.getContext("webgl2", {
        alpha: true,
        antialias: true,
      });
      if (!context) return null;
      const renderer = new WebGLRenderer({ canvas, context, alpha: true });
      renderer.toneMapping = ACESFilmicToneMapping;
      renderer.toneMappingExposure = 1.15;
      return { canvas, renderer, materials: createMaterials() };
    },
    giveBack(stage: Stage<M>) {
      if (spare || stage.renderer.getContext().isContextLost()) {
        disposeStage(stage);
        return;
      }
      // Its drawing buffer is most of what it holds.
      stage.renderer.setSize(1, 1, false);
      spare = stage;
    },
  };
}

/** Moves `from` toward `to` for this frame; higher rates are snappier. */
export type Approach = (from: number, to: number, rate: number) => number;

export interface Turntable {
  /** Whether it's on the page yet. */
  isReady(): boolean;
  /** Draws until everything is still again. */
  turn(): void;
  dispose(): void;
}

/**
 * Shows `object` in `host`, on the stage's canvas, which it adds there once its
 * shaders have compiled, which doesn't block. It swings in from `enter`, spins
 * when dragged and swings back to `rest` when let go. It draws only while
 * something moves.
 */
export function mountTurntable(
  host: HTMLElement,
  {
    stage: { canvas, renderer },
    object,
    size,
    rest,
    enter,
    reduceMotion,
    animate,
    draw,
    onLost,
    onDisposed,
  }: {
    stage: Stage<Materials>;
    object: Group;
    /** How big `object` is, face on. */
    size: { width: number; height: number };
    rest: Pose;
    enter: Pose;
    reduceMotion: boolean;
    /** Moves what else moves, each frame. Says whether all of it is still. */
    animate: (now: number, seconds: number, approach: Approach) => boolean;
    /** Called right before each draw. */
    draw?: (pose: Pose) => void;
    /** The GPU dropped the context: there is nothing left to draw on. */
    onLost: () => void;
    /** Called once nothing here uses the stage and the object any more. */
    onDisposed: () => void;
  },
): Turntable {
  const scene = new Scene();
  scene.add(object);
  const camera = new PerspectiveCamera(FIELD_OF_VIEW, 1, 1, 5000);
  const pose = { ...(reduceMotion ? rest : enter) };
  const goal = { ...rest };
  let ready = false;
  let frame = 0;
  let last = 0;
  let inView = true;
  /** Where a drag started, and how the object sat then. */
  let pointer: (Pose & { id: number; x: number; y: number }) | null = null;

  const render = () => {
    object.rotation.set(pose.pitch, pose.yaw, 0);
    draw?.(pose);
    renderer.render(scene, camera);
  };
  const step = (now: number) => {
    // A frame can be stamped before the turn that asked for it.
    const seconds = MathUtils.clamp((now - last) / 1000, 0, 0.05);
    last = now;
    const approach: Approach = (from, to, rate) => {
      const next = reduceMotion
        ? to
        : from + (to - from) * (1 - Math.exp(-rate * seconds));
      return Math.abs(to - next) < 0.001 ? to : next;
    };
    pose.yaw = approach(pose.yaw, goal.yaw, FOLLOW);
    pose.pitch = approach(pose.pitch, goal.pitch, FOLLOW);
    const still =
      animate(now, seconds, approach) &&
      pose.yaw === goal.yaw &&
      pose.pitch === goal.pitch;
    render();
    frame = inView && !still ? requestAnimationFrame(step) : 0;
  };
  const turn = () => {
    if (!ready || frame) return;
    last = performance.now();
    frame = requestAnimationFrame(step);
  };

  const fit = () => {
    const { clientWidth: width, clientHeight: height } = host;
    if (!ready || !width || !height) return;
    renderer.setPixelRatio(Math.min(window.devicePixelRatio, 2));
    renderer.setSize(width, height, false);
    camera.aspect = width / height;
    const reach = Math.hypot(size.width, size.height) / 2;
    const half = Math.tan(MathUtils.degToRad(camera.fov / 2));
    camera.position.z = (ROOM * reach) / (half * Math.min(1, camera.aspect));
    camera.updateProjectionMatrix();
    render();
  };

  const onPointerDown = (event: PointerEvent) => {
    if (event.button !== 0) return;
    // From where it is, so catching it on its way back doesn't jump.
    pointer = {
      id: event.pointerId,
      x: event.clientX,
      y: event.clientY,
      yaw: pose.yaw,
      pitch: pose.pitch,
    };
    canvas.setPointerCapture(event.pointerId);
  };
  const onPointerMove = (event: PointerEvent) => {
    if (pointer?.id !== event.pointerId) return;
    goal.yaw = pointer.yaw + (event.clientX - pointer.x) * RADIANS_PER_PIXEL;
    const pitch =
      pointer.pitch + (event.clientY - pointer.y) * RADIANS_PER_PIXEL;
    goal.pitch = MathUtils.clamp(pitch, -MAX_PITCH, MAX_PITCH);
    turn();
  };
  const onPointerEnd = (event: PointerEvent) => {
    if (pointer?.id !== event.pointerId) return;
    pointer = null;
    // Back to rest the short way, however many turns it was given.
    const turns = Math.round((pose.yaw - rest.yaw) / (Math.PI * 2));
    goal.yaw = rest.yaw + turns * Math.PI * 2;
    goal.pitch = rest.pitch;
    turn();
  };
  const listeners = new AbortController();
  const { signal } = listeners;
  canvas.addEventListener("pointerdown", onPointerDown, { signal });
  canvas.addEventListener("pointermove", onPointerMove, { signal });
  canvas.addEventListener("pointerup", onPointerEnd, { signal });
  canvas.addEventListener("pointercancel", onPointerEnd, { signal });
  canvas.addEventListener("lostpointercapture", onPointerEnd, { signal });
  canvas.addEventListener("webglcontextlost", onLost, { signal });

  const compiled = renderer.compileAsync(scene, camera).then(() => {
    if (signal.aborted) return;
    ready = true;
    host.append(canvas);
    fit();
    turn();
  });
  const resize = new ResizeObserver(fit);
  resize.observe(host);
  const view = new IntersectionObserver((entries) => {
    inView = entries[entries.length - 1].isIntersecting;
    if (inView) turn();
  });
  view.observe(host);

  return {
    isReady: () => ready,
    turn,
    dispose() {
      cancelAnimationFrame(frame);
      resize.disconnect();
      view.disconnect();
      listeners.abort();
      canvas.remove();
      // Disposing of a material mid-compile would break the compile.
      void compiled.finally(() => {
        object.traverse((node) => {
          if (node instanceof Mesh) (node.geometry as BufferGeometry).dispose();
        });
        onDisposed();
      });
    },
  };
}

export function roundedRect(
  width: number,
  height: number,
  radius: number,
): Shape {
  const x = width / 2;
  const y = height / 2;
  const r = Math.min(radius, x, y);
  return new Shape()
    .moveTo(-x + r, -y)
    .lineTo(x - r, -y)
    .absarc(x - r, -y + r, r, -Math.PI / 2, 0)
    .lineTo(x, y - r)
    .absarc(x - r, y - r, r, 0, Math.PI / 2)
    .lineTo(-x + r, y)
    .absarc(-x + r, y - r, r, Math.PI / 2, Math.PI)
    .lineTo(-x, -y + r)
    .absarc(-x + r, -y + r, r, Math.PI, Math.PI * 1.5) as Shape;
}

/** `css` as a colour three.js reads, which knows only the older syntaxes. */
export function resolveColor(css: string): Color {
  const canvas = document.createElement("canvas");
  canvas.width = canvas.height = 1;
  const ctx = canvas.getContext("2d");
  if (!ctx) return new Color("#7b8cde");
  ctx.fillStyle = css;
  ctx.fillRect(0, 0, 1, 1);
  const [r, g, b] = ctx.getImageData(0, 0, 1, 1).data;
  return new Color().setRGB(r / 255, g / 255, b / 255, SRGBColorSpace);
}
