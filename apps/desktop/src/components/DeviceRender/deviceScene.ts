import {
  ACESFilmicToneMapping,
  CanvasTexture,
  CapsuleGeometry,
  Color,
  ExtrudeGeometry,
  Group,
  MathUtils,
  Mesh,
  MeshBasicMaterial,
  MeshMatcapMaterial,
  PerspectiveCamera,
  RingGeometry,
  Scene,
  Shape,
  ShapeGeometry,
  SRGBColorSpace,
  WebGLRenderer,
  type BufferGeometry,
  type Material,
} from "three";
import { BRANDMARK_CENTER, BRANDMARK_NOTES } from "@/components/icons";
import type { DeviceModel } from "@/lib/devices/deviceModel";
import { studioLight } from "./studioLight";

export interface DeviceScene {
  setSyncPercent(percent: number | null): void;
  /** Awake, it floats with its screen on; asleep, it winds down and goes dark. */
  setAwake(awake: boolean): void;
  dispose(): void;
}

interface DeviceSceneOptions {
  model: DeviceModel;
  /** Any CSS colour. */
  accent: string;
  reduceMotion: boolean;
  syncPercent: number | null;
  awake: boolean;
  /** The GPU dropped the context: there is nothing left to draw on. */
  onLost: () => void;
}

/** How it sits, and where it swings in from, in radians. */
const REST = { yaw: 0, pitch: 0.06 };
/** With reduced motion there's no orbit to show its edge. */
const STILL = { yaw: -0.48, pitch: 0.1 };
const ENTER_YAW = -1;
/** Dragging turns it this far at most, so its blank back never shows. */
const MAX_YAW = 1;
const MAX_PITCH = 0.45;
const RADIANS_PER_PIXEL = 0.01;
/** How fast it follows; higher is snappier. */
const FOLLOW = 9;

/**
 * Its idle motion. It turns as if the viewer circled in front of it, up and
 * down as far as `pitch` and side to side as far as `yaw` (radians), while it
 * bobs by a share of its height. Each `every` is a cycle's seconds; they
 * don't line up, so the motion never visibly repeats.
 */
const ORBIT = { yaw: 0.72, pitch: 0.2, every: 19 };
const BOB = { by: 0.035, every: 9.6 };
const ROLL = { by: 0.02, every: 11.3 };
/** Where in its orbit it starts: turned aside, so one that's asleep shows its edge. */
const ORBIT_START = 0.88;
/** How fast it winds down and gets going again, and its screen goes off and on. */
const WIND_DOWN = 1;
const SPIN_UP = 1.4;
const SCREEN_OFF = 5;
const SCREEN_ON = 9;
/** Its idle motion is too slow for 60 frames a second to look any smoother than 30. */
const DRIFT_FRAME_MS = 1000 / 30 - 4;
/** Wide, so near edges loom as it turns. */
const FIELD_OF_VIEW = 40;
/** Room around it to turn and bob in, as a multiple of its size. */
const ROOM = 1.13;

/** The body's rounded edge, in millimetres. */
const EDGE = 1.6;
const SCREEN_TEXTURE_HEIGHT = 1024;

/**
 * Draws a generic device in `host`, on a canvas it adds there once its
 * shaders have compiled, which doesn't block. Null where
 * WebGL 2 isn't available. It floats while it's awake and in view; asleep,
 * scrolled away, or at rest with reduced motion, it draws nothing.
 */
export function mountDeviceScene(
  host: HTMLElement,
  {
    model,
    accent,
    reduceMotion,
    syncPercent,
    awake,
    onLost,
  }: DeviceSceneOptions,
): DeviceScene | null {
  const stage = takeStage();
  if (!stage) return null;
  const { renderer, canvas, materials } = stage;
  const scene = new Scene();

  const screen = document.createElement("canvas");
  screen.height = SCREEN_TEXTURE_HEIGHT;
  screen.width = Math.round(
    (SCREEN_TEXTURE_HEIGHT * model.screen.width) / model.screen.height,
  );
  paintScreen(screen, model, accent, syncPercent);
  const texture = new CanvasTexture(screen);
  texture.colorSpace = SRGBColorSpace;
  texture.anisotropy = 8;

  materials.metal.color.copy(resolveColor(accent));
  materials.display.map = texture;
  const device = buildDevice(model, materials);
  scene.add(device);
  const camera = new PerspectiveCamera(FIELD_OF_VIEW, 1, 1, 5000);

  const rest = reduceMotion ? STILL : REST;
  const pose = { ...rest, yaw: reduceMotion ? rest.yaw : ENTER_YAW };
  const goal = { ...rest };
  let ready = false;
  let frame = 0;
  let last = 0;
  let inView = true;
  let pointer: { id: number; x: number; y: number } | null = null;
  /** Seconds into its idle motion. */
  let floated = ORBIT.every * ORBIT_START;
  /** How much of its idle speed it has, and of its screen's brightness. */
  let speed = awake ? 1 : 0;
  let glow = speed;
  /** How much of the idle motion shows: none while it's dragged. */
  let idle = 0;
  /** Nothing is moving but its idle motion. */
  let drifting = false;

  const cycle = (every: number) => (floated * Math.PI * 2) / every;
  const render = () => {
    const orbit = cycle(ORBIT.every);
    device.rotation.set(
      pose.pitch + idle * ORBIT.pitch * Math.cos(orbit),
      pose.yaw + idle * ORBIT.yaw * Math.sin(orbit),
      idle * ROLL.by * Math.sin(cycle(ROLL.every)),
    );
    device.position.y =
      idle * BOB.by * model.height * Math.sin(cycle(BOB.every));
    materials.display.opacity = glow;
    renderer.render(scene, camera);
  };
  const step = (now: number) => {
    if (drifting && !pointer && now - last < DRIFT_FRAME_MS) {
      frame = requestAnimationFrame(step);
      return;
    }
    // A frame can be stamped before the turn that asked for it.
    const seconds = MathUtils.clamp((now - last) / 1000, 0, 0.05);
    last = now;
    const approach = (from: number, to: number, rate: number) => {
      const next = reduceMotion
        ? to
        : from + (to - from) * (1 - Math.exp(-rate * seconds));
      return Math.abs(to - next) < 0.001 ? to : next;
    };
    const on = awake ? 1 : 0;
    const floating = reduceMotion || pointer ? 0 : 1;
    speed = approach(speed, on, awake ? SPIN_UP : WIND_DOWN);
    glow = approach(glow, on, awake ? SCREEN_ON : SCREEN_OFF);
    idle = approach(idle, floating, FOLLOW);
    pose.yaw = approach(pose.yaw, goal.yaw, FOLLOW);
    pose.pitch = approach(pose.pitch, goal.pitch, FOLLOW);
    floated += seconds * speed;
    render();
    const still =
      speed === on &&
      glow === on &&
      idle === floating &&
      pose.yaw === goal.yaw &&
      pose.pitch === goal.pitch;
    const resting = still && (reduceMotion || !awake);
    drifting = still;
    frame = inView && !resting ? requestAnimationFrame(step) : 0;
  };
  const turn = () => {
    if (!ready || frame) return;
    last = performance.now();
    drifting = false;
    frame = requestAnimationFrame(step);
  };

  const fit = () => {
    const { clientWidth: width, clientHeight: height } = host;
    if (!ready || !width || !height) return;
    renderer.setPixelRatio(Math.min(window.devicePixelRatio, 2));
    renderer.setSize(width, height, false);
    camera.aspect = width / height;
    const reach = Math.hypot(model.width, model.height) / 2;
    const half = Math.tan(MathUtils.degToRad(camera.fov / 2));
    camera.position.z = (ROOM * reach) / (half * Math.min(1, camera.aspect));
    camera.updateProjectionMatrix();
    render();
  };

  const onPointerDown = (event: PointerEvent) => {
    if (event.button !== 0) return;
    pointer = { id: event.pointerId, x: event.clientX, y: event.clientY };
    canvas.setPointerCapture(event.pointerId);
  };
  const onPointerMove = (event: PointerEvent) => {
    if (pointer?.id !== event.pointerId) return;
    const yaw = rest.yaw + (event.clientX - pointer.x) * RADIANS_PER_PIXEL;
    const pitch = rest.pitch + (event.clientY - pointer.y) * RADIANS_PER_PIXEL;
    goal.yaw = MathUtils.clamp(yaw, -MAX_YAW, MAX_YAW);
    goal.pitch = MathUtils.clamp(pitch, -MAX_PITCH, MAX_PITCH);
    turn();
  };
  const onPointerEnd = () => {
    pointer = null;
    Object.assign(goal, rest);
    turn();
  };
  const listeners = new AbortController();
  const { signal } = listeners;
  canvas.addEventListener("pointerdown", onPointerDown, { signal });
  canvas.addEventListener("pointermove", onPointerMove, { signal });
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
    setSyncPercent(percent) {
      paintScreen(screen, model, accent, percent);
      texture.needsUpdate = true;
      if (ready && !frame) render();
    },
    setAwake(next) {
      awake = next;
      turn();
    },
    dispose() {
      cancelAnimationFrame(frame);
      resize.disconnect();
      view.disconnect();
      listeners.abort();
      canvas.remove();
      // Disposing of a material mid-compile would break the compile.
      void compiled.finally(() => {
        disposeGeometry(device);
        materials.display.map = null;
        texture.dispose();
        returnStage(stage);
      });
    },
  };
}

/** A canvas with its context and materials, whose shaders outlast one scene. */
interface Stage {
  canvas: HTMLCanvasElement;
  renderer: WebGLRenderer;
  materials: ReturnType<typeof createMaterials>;
}

/**
 * The last stage returned, for the next scene. Making one takes a WebGL
 * context and compiles shaders, and WebKit is slow to free what it held.
 */
let spare: Stage | null = null;

function takeStage(): Stage | null {
  const kept = spare;
  spare = null;
  if (kept && !kept.renderer.getContext().isContextLost()) return kept;
  if (kept) disposeStage(kept);

  const canvas = document.createElement("canvas");
  canvas.className = "device-render__canvas";
  const context = canvas.getContext("webgl2", { alpha: true, antialias: true });
  if (!context) return null;
  const renderer = new WebGLRenderer({ canvas, context, alpha: true });
  renderer.toneMapping = ACESFilmicToneMapping;
  renderer.toneMappingExposure = 1.15;
  return { canvas, renderer, materials: createMaterials() };
}

function returnStage(stage: Stage) {
  if (spare || stage.renderer.getContext().isContextLost()) {
    disposeStage(stage);
    return;
  }
  // Its drawing buffer is most of what it holds.
  stage.renderer.setSize(1, 1, false);
  spare = stage;
}

function disposeStage({ renderer, materials }: Stage) {
  materials.metal.matcap?.dispose();
  for (const material of Object.values(materials)) material.dispose();
  renderer.dispose();
  renderer.forceContextLoss();
}

/** Simple ones, which compile fast and are cheap to draw. */
function createMaterials() {
  const matcap = studioLight();
  return {
    metal: new MeshMatcapMaterial({ matcap }),
    /** The panel while it's off, under what it shows. */
    off: new MeshMatcapMaterial({ matcap, color: "#1c1c1f" }),
    // Unlit: reflections would wash the borders out to grey.
    glass: new MeshBasicMaterial({ color: "#08080a" }),
    detail: new MeshBasicMaterial({ color: "#46464c" }),
    display: new MeshBasicMaterial({ toneMapped: false, transparent: true }),
  };
}

function buildDevice(
  { width, height, depth, radius, screen, front }: DeviceModel,
  { metal, off, glass, detail, display }: Stage["materials"],
): Group {
  const device = new Group();
  const face = depth / 2;
  const add = (geometry: BufferGeometry, material: Material, z: number) => {
    const mesh = new Mesh(geometry, material);
    mesh.position.z = z;
    device.add(mesh);
    return mesh;
  };
  const body = new ExtrudeGeometry(
    roundedRect(width - 2 * EDGE, height - 2 * EDGE, radius - EDGE),
    {
      depth: depth - 2 * EDGE,
      bevelSize: EDGE,
      bevelThickness: EDGE,
      bevelSegments: 6,
      curveSegments: 24,
    },
  );
  body.translate(0, 0, -(depth - 2 * EDGE) / 2);
  add(body, metal, 0);

  const rim = EDGE * 0.7;
  add(
    new ShapeGeometry(
      roundedRect(width - 2 * rim, height - 2 * rim, radius - rim),
      24,
    ),
    glass,
    face + 0.06,
  );

  const panel = new ShapeGeometry(
    roundedRect(screen.width, screen.height, screen.radius),
    24,
  );
  const { position, uv } = panel.attributes;
  for (let i = 0; i < position.count; i++) {
    uv.setXY(
      i,
      position.getX(i) / screen.width + 0.5,
      position.getY(i) / screen.height + 0.5,
    );
  }
  add(panel, off, face + 0.1);
  add(panel, display, face + 0.14);

  for (const [length, y] of [
    [13, height * 0.12 + 25],
    [24, height * 0.12],
  ]) {
    const button = add(new CapsuleGeometry(0.75, length, 6, 14), metal, 0);
    button.position.set(width / 2, y, 0);
  }

  if (front === "home_button") {
    const y = (screen.height / 2 + height / 2) / 2;
    add(new RingGeometry(5, 5.6, 48), detail, face + 0.14).position.y = -y;
    add(
      new ShapeGeometry(roundedRect(12, 1.4, 0.7)),
      detail,
      face + 0.14,
    ).position.y = y;
  }
  return device;
}

function roundedRect(width: number, height: number, radius: number): Shape {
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

/** The brandmark on the accent, in a ring of progress while it syncs. */
function paintScreen(
  canvas: HTMLCanvasElement,
  { screen, front }: DeviceModel,
  accent: string,
  syncPercent: number | null,
) {
  const ctx = canvas.getContext("2d");
  if (!ctx) return;
  const { width, height } = canvas;
  const centerX = width / 2;
  const centerY = height / 2;
  const unit = Math.min(width, height);

  ctx.fillStyle = accent;
  ctx.fillRect(0, 0, width, height);
  // Dark enough for white on any accent.
  const shade = ctx.createLinearGradient(0, 0, width * 0.4, height);
  shade.addColorStop(0, "rgb(0 0 0 / 30%)");
  shade.addColorStop(1, "rgb(0 0 0 / 70%)");
  ctx.fillStyle = shade;
  ctx.fillRect(0, 0, width, height);

  const syncing = syncPercent != null;
  ctx.save();
  ctx.translate(centerX, centerY);
  // The glyph is about 680 units tall.
  const scale = (unit * (syncing ? 0.36 : 0.5)) / 680;
  ctx.scale(scale, scale);
  ctx.translate(-BRANDMARK_CENTER.x, -BRANDMARK_CENTER.y);
  ctx.fillStyle = "#fff";
  ctx.fill(new Path2D(BRANDMARK_NOTES), "evenodd");
  ctx.restore();

  if (syncing) {
    const radius = unit * 0.34;
    const start = -Math.PI / 2;
    ctx.lineWidth = unit * 0.045;
    ctx.lineCap = "round";
    ctx.strokeStyle = "rgb(255 255 255 / 22%)";
    ctx.beginPath();
    ctx.arc(centerX, centerY, radius, 0, Math.PI * 2);
    ctx.stroke();
    if (syncPercent > 0) {
      ctx.strokeStyle = "#fff";
      ctx.beginPath();
      ctx.arc(
        centerX,
        centerY,
        radius,
        start,
        start + (Math.PI * 2 * Math.min(syncPercent, 100)) / 100,
      );
      ctx.stroke();
    }
  }

  // A glare across the top corner.
  const glare = ctx.createLinearGradient(0, 0, width, width * 0.9);
  glare.addColorStop(0, "rgb(255 255 255 / 11%)");
  glare.addColorStop(0.5, "rgb(255 255 255 / 5%)");
  glare.addColorStop(0.501, "rgb(255 255 255 / 0%)");
  ctx.fillStyle = glare;
  ctx.fillRect(0, 0, width, height);

  const mm = height / screen.height;
  ctx.fillStyle = "#000";
  ctx.beginPath();
  if (front === "punch") ctx.arc(centerX, 5.2 * mm, 2.1 * mm, 0, Math.PI * 2);
  if (front === "pill") {
    ctx.roundRect(centerX - 10 * mm, 2.6 * mm, 20 * mm, 5.8 * mm, 2.9 * mm);
  }
  ctx.fill();
}

/** `css` as a colour three.js reads, which knows only the older syntaxes. */
function resolveColor(css: string): Color {
  const canvas = document.createElement("canvas");
  canvas.width = canvas.height = 1;
  const ctx = canvas.getContext("2d");
  if (!ctx) return new Color("#7b8cde");
  ctx.fillStyle = css;
  ctx.fillRect(0, 0, 1, 1);
  const [r, g, b] = ctx.getImageData(0, 0, 1, 1).data;
  return new Color().setRGB(r / 255, g / 255, b / 255, SRGBColorSpace);
}

function disposeGeometry(root: Group) {
  root.traverse((node) => {
    if (node instanceof Mesh) (node.geometry as BufferGeometry).dispose();
  });
}
