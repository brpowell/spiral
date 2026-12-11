import {
  ACESFilmicToneMapping,
  CanvasTexture,
  CapsuleGeometry,
  CircleGeometry,
  Color,
  ExtrudeGeometry,
  Group,
  MathUtils,
  Mesh,
  MeshBasicMaterial,
  MeshMatcapMaterial,
  PerspectiveCamera,
  PlaneGeometry,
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
  /** Awake, its screen is on; asleep, it goes dark. */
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

/** How it sits, turned in toward the page and tipped up, and where it swings in from, in radians. */
const REST = { yaw: 0.5, pitch: -0.15 };
const ENTER = { yaw: 1, pitch: -0.05 };
/** Dragging spins it all the way round, but tips it only this far. */
const MAX_PITCH = 0.45;
const RADIANS_PER_PIXEL = 0.01;
/** How fast it follows; higher is snappier. */
const FOLLOW = 9;

/** How fast the sync ring eases to each new percentage. */
const PROGRESS_FOLLOW = 3;
/**
 * While it syncs, the brandmark turns as it does on the pairing code: it
 * winds up, whips round, settles, dipping in size on the way. Then it rests.
 */
const MARK_TURN_MS = 1510;
const MARK_REST_MS = 600;
const MARK_TURN_EASE = cubicBezier(0.6, 0, 0.1, 1);
const MARK_DIP_EASE = cubicBezier(0.42, 0, 0.58, 1);
const MARK_DIP = 0.86;
/** The brandmark's height on the screen, as a share of its width. */
const MARK_SIZE = 0.5;
const MARK_SIZE_SYNCING = 0.36;
/** How fast the ring fades in, drawing in to size, and out, spreading. */
const RING_FADE = 7;
/** How much wider the ring is when it's all but gone. */
const RING_SPREAD = 0.3;
/** How fast it shrinks into the ring, and grows back once it's gone. */
const MARK_RESIZE = 6;
/** How fast its screen goes off and on. */
const SCREEN_OFF = 5;
const SCREEN_ON = 9;
/** Wide, so near edges loom as it turns. */
const FIELD_OF_VIEW = 40;
/** Room around it to turn in, as a multiple of its size. */
const ROOM = 1.13;

/** The back is matte, and darker than the frame so it doesn't glare. */
const BACK_SHADE = 0.5;
/** The body's rounded edge, in millimetres. */
const EDGE = 1.6;
const SCREEN_TEXTURE_HEIGHT = 1024;

/**
 * Draws a generic device in `host`, on a canvas it adds there once its
 * shaders have compiled, which doesn't block. Null where WebGL 2 isn't
 * available. It swings in, then draws only when something changes, and
 * every frame while it syncs, for the brandmark's turn.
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

  const tint = resolveColor(accent);
  materials.metal.color.copy(tint);
  materials.back.color.copy(tint).multiplyScalar(BACK_SHADE);
  materials.display.map = texture;
  const device = buildDevice(model, materials);
  scene.add(device);
  const camera = new PerspectiveCamera(FIELD_OF_VIEW, 1, 1, 5000);

  const pose = { ...(reduceMotion ? REST : ENTER) };
  const goal = { ...REST };
  let ready = false;
  let frame = 0;
  let last = 0;
  let inView = true;
  /** Where a drag started, and how the device sat then. */
  let pointer: {
    id: number;
    x: number;
    y: number;
    yaw: number;
    pitch: number;
  } | null = null;
  /** How bright its screen is. */
  let glow = awake ? 1 : 0;
  /** How full the sync ring is drawn, on its way to `syncPercent`. */
  let shown = syncPercent;
  /** How much of the ring shows; it fades and spreads as it goes. */
  let ringShows = syncPercent == null ? 0 : 1;
  const ringGoal = () => (syncPercent == null ? 0 : 1);
  /** When the brandmark's current turn began; null while it rests. */
  let turnedAt: number | null = null;
  /** How far through its turn the brandmark is, from 0 to 1. */
  let into = 1;
  const markSizeFor = () =>
    syncPercent == null ? MARK_SIZE : MARK_SIZE_SYNCING;
  /** Its height on the screen, easing to `markSizeFor()`. */
  let markSize = markSizeFor();
  const mark = device.getObjectByName("mark") as Mesh;

  const placeMark = () => {
    const dip =
      into < 0.5
        ? 1 + (MARK_DIP - 1) * MARK_DIP_EASE(into * 2)
        : MARK_DIP + (1 - MARK_DIP) * MARK_DIP_EASE(into * 2 - 1);
    mark.scale.setScalar(markSize * model.screen.width * MARK_SPAN * dip);
    // Clockwise, from a full turn back to upright.
    mark.rotation.z = Math.PI * 2 * (1 - MARK_TURN_EASE(into));
  };
  placeMark();

  const render = () => {
    device.rotation.set(pose.pitch, pose.yaw, 0);
    materials.display.opacity = glow;
    materials.mark.opacity = glow;
    renderer.render(scene, camera);
  };
  const step = (now: number) => {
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
    glow = approach(glow, on, awake ? SCREEN_ON : SCREEN_OFF);
    pose.yaw = approach(pose.yaw, goal.yaw, FOLLOW);
    pose.pitch = approach(pose.pitch, goal.pitch, FOLLOW);
    const filling = syncPercent != null && shown !== syncPercent;
    if (filling || ringShows !== ringGoal()) {
      if (shown != null && syncPercent != null) {
        shown = approach(shown, syncPercent, PROGRESS_FOLLOW);
      }
      ringShows = approach(ringShows, ringGoal(), RING_FADE);
      paint();
    }
    if (!reduceMotion && (syncPercent != null || turnedAt != null)) {
      turnedAt ??= now;
      const elapsed = (now - turnedAt) % (MARK_TURN_MS + MARK_REST_MS);
      // Once it ends, the turn under way finishes before the mark rests.
      if (syncPercent == null && elapsed >= MARK_TURN_MS) turnedAt = null;
      into = Math.min(1, elapsed / MARK_TURN_MS);
    }
    markSize = approach(markSize, markSizeFor(), MARK_RESIZE);
    placeMark();
    render();
    const still =
      glow === on &&
      pose.yaw === goal.yaw &&
      pose.pitch === goal.pitch &&
      (syncPercent == null || shown === syncPercent) &&
      ringShows === ringGoal() &&
      turnedAt == null &&
      markSize === markSizeFor();
    frame = inView && !still ? requestAnimationFrame(step) : 0;
  };
  const paint = () => {
    paintScreen(screen, model, accent, ringShows > 0 ? shown : null, ringShows);
    texture.needsUpdate = true;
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
    const reach = Math.hypot(model.width, model.height) / 2;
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
    const turns = Math.round((pose.yaw - REST.yaw) / (Math.PI * 2));
    goal.yaw = REST.yaw + turns * Math.PI * 2;
    goal.pitch = REST.pitch;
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
    setSyncPercent(percent) {
      const starting = syncPercent == null;
      syncPercent = percent;
      // Full at once when it starts or starts over, eased between. When it
      // ends, the ring keeps what it showed as it fades.
      if (percent != null && (starting || shown == null || percent < shown)) {
        shown = percent;
      }
      if (!ready) {
        ringShows = ringGoal();
        markSize = markSizeFor();
        placeMark();
        paint();
      }
      turn();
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
  materials.back.matcap?.dispose();
  materials.mark.map?.dispose();
  for (const material of Object.values(materials)) material.dispose();
  renderer.dispose();
  renderer.forceContextLoss();
}

/** Simple ones, which compile fast and are cheap to draw. */
function createMaterials() {
  const matcap = studioLight();
  return {
    metal: new MeshMatcapMaterial({ matcap }),
    /** The matte back, tinted to match. */
    back: new MeshMatcapMaterial({ matcap: studioLight("matte") }),
    /** The panel while it's off, under what it shows. */
    off: new MeshMatcapMaterial({ matcap, color: "#1c1c1f" }),
    // Unlit: reflections would wash the borders out to grey.
    glass: new MeshBasicMaterial({ color: "#08080a" }),
    detail: new MeshBasicMaterial({ color: "#46464c" }),
    display: new MeshBasicMaterial({ toneMapped: false, transparent: true }),
    mark: new MeshBasicMaterial({
      map: paintMark(),
      toneMapped: false,
      transparent: true,
    }),
  };
}

function buildDevice(
  { width, height, depth, radius, screen, front }: DeviceModel,
  { metal, back, off, glass, detail, display, mark }: Stage["materials"],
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

  const shell = new ShapeGeometry(
    roundedRect(width - 2 * rim, height - 2 * rim, radius - rim),
    24,
  );
  shell.rotateY(Math.PI);
  add(shell, back, -face - 0.06);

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
  // Its own layer, so it turns without repainting the screen.
  const brandmark = add(new PlaneGeometry(1, 1), mark, face + 0.18);
  brandmark.name = "mark";
  brandmark.renderOrder = 1;

  for (const [length, y] of [
    [13, height * 0.12 + 25],
    [24, height * 0.12],
  ]) {
    const button = add(new CapsuleGeometry(0.75, length, 6, 14), metal, 0);
    button.position.set(width / 2, y, 0);
  }

  addCamera(device, width, height, face, metal, glass, detail);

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

/** Cameras are about the same size on any device: a phone's, this wide. */
const CAMERA_SCALE = 75;

/**
 * A generic camera on the back: two lenses in an upright pill, with a flash
 * beside it, in the corner that's top left from behind.
 */
function addCamera(
  device: Group,
  width: number,
  height: number,
  face: number,
  metal: Material,
  glass: Material,
  detail: Material,
) {
  const scale = Math.min(width, CAMERA_SCALE);
  const lens = scale * 0.065;
  const gap = lens * 0.5;
  const pillWidth = 2 * (lens + gap);
  const pillHeight = 4 * lens + 3 * gap;
  const inset = scale * 0.09;
  const x = width / 2 - inset - pillWidth / 2;
  const y = height / 2 - inset - pillHeight / 2;
  const rise = 0.6;
  const bevel = 0.4;

  const pill = new ExtrudeGeometry(
    roundedRect(pillWidth - 2 * bevel, pillHeight - 2 * bevel, pillWidth / 2),
    {
      depth: rise,
      bevelSize: bevel,
      bevelThickness: bevel,
      bevelSegments: 3,
      curveSegments: 16,
    },
  );
  pill.translate(x, y, -face - rise - bevel);
  device.add(new Mesh(pill, metal));

  // Facing out of the back, just proud of what they sit on.
  const onBack = (
    geometry: BufferGeometry,
    material: Material,
    at: [number, number],
    z: number,
  ) => {
    geometry.rotateY(Math.PI);
    geometry.translate(at[0], at[1], z);
    device.add(new Mesh(geometry, material));
  };
  const top = -face - rise - 2 * bevel - 0.05;
  for (const dy of [lens + gap / 2, -lens - gap / 2]) {
    onBack(new RingGeometry(lens, lens * 1.15, 40), detail, [x, y + dy], top);
    onBack(new CircleGeometry(lens, 40), glass, [x, y + dy], top);
  }
  const flash: [number, number] = [x - pillWidth / 2 - lens * 0.9, y + lens];
  onBack(new CircleGeometry(lens * 0.32, 24), detail, flash, -face - 0.1);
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

/** The accent, in a ring of progress while it syncs. The brandmark is drawn over it. */
function paintScreen(
  canvas: HTMLCanvasElement,
  { screen, front }: DeviceModel,
  accent: string,
  syncPercent: number | null,
  /** How much of the ring shows, from 0 to 1. */
  ringShows = 1,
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

  if (syncPercent != null) {
    ctx.save();
    ctx.globalAlpha = ringShows;
    const radius = unit * 0.34 * (1 + RING_SPREAD * (1 - ringShows));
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
    ctx.restore();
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

/** Glyph units across the brandmark's texture, with room round the glyph to turn in. */
const MARK_SPAN = 760 / 680;
const MARK_TEXTURE_SIZE = 512;

/** The brandmark in white, centred on a clear square. */
function paintMark(): CanvasTexture {
  const canvas = document.createElement("canvas");
  canvas.width = canvas.height = MARK_TEXTURE_SIZE;
  const ctx = canvas.getContext("2d");
  if (ctx) {
    const scale = MARK_TEXTURE_SIZE / 760;
    ctx.translate(MARK_TEXTURE_SIZE / 2, MARK_TEXTURE_SIZE / 2);
    ctx.scale(scale, scale);
    ctx.translate(-BRANDMARK_CENTER.x, -BRANDMARK_CENTER.y);
    ctx.fillStyle = "#fff";
    ctx.fill(new Path2D(BRANDMARK_NOTES), "evenodd");
  }
  const texture = new CanvasTexture(canvas);
  texture.colorSpace = SRGBColorSpace;
  texture.anisotropy = 8;
  return texture;
}

/** A CSS `cubic-bezier()` timing function. */
function cubicBezier(x1: number, y1: number, x2: number, y2: number) {
  const at = (t: number, a: number, b: number) =>
    3 * a * t * (1 - t) ** 2 + 3 * b * t * t * (1 - t) + t ** 3;
  return (x: number) => {
    let low = 0;
    let high = 1;
    for (let i = 0; i < 24; i++) {
      const t = (low + high) / 2;
      if (at(t, x1, x2) < x) low = t;
      else high = t;
    }
    return at((low + high) / 2, y1, y2);
  };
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
