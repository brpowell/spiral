import {
  CanvasTexture,
  CylinderGeometry,
  Group,
  Mesh,
  MeshBasicMaterial,
  MeshMatcapMaterial,
  RingGeometry,
  SRGBColorSpace,
} from "three";
import { studioLight } from "@/lib/scene3d/studioLight";
import {
  createStagePool,
  mountTurntable,
  type Approach,
} from "@/lib/scene3d/turntable";

export interface CdSceneState {
  /** It spins while the drive works on it. */
  spinning: boolean;
  /** How much of it the laser has written, from 0 to 1. */
  written: number;
}

export interface CdScene {
  update(state: CdSceneState): void;
  dispose(): void;
}

/** How it sits, turned in toward the page and tipped up, and where it swings in from, in radians. */
const REST = { yaw: 0.42, pitch: -0.2 };
const ENTER = { yaw: 1.2, pitch: -0.05 };

/** A CD's measures, in millimetres from its centre. */
const OUTER = 60;
const HOLE = 7.5;
/** The clear plastic hub ends here, and the silver starts. */
const HUB = 18;
const STACKING_RING = 16.8;
/** Where the laser starts, and how far out it can get. */
const DATA_START = 23;
const DATA_END = 58.4;
/** Thicker than the real 1.2, so its edge shows at this size. */
const THICKNESS = 1.7;
/** What the camera fits: a circle needs no room for corners. */
const FRAME = { width: 82, height: 82 };

const TEXTURE_SIZE = 1024;
const PX = TEXTURE_SIZE / (OUTER * 2);

/** In radians a second: much slower than a drive, so it can be seen. */
const SPIN = 3.2;
/** How fast it gets up to speed. */
const SPIN_UP = 1.6;
/** What it slows down from at least, so the way back to upright is short. */
const SLOWEST_STOP = 2;
const WRITTEN_FOLLOW = 3;
/** The sheen stays with the light, and swings across as the disc turns. */
const SHEEN_PER_YAW = 1.5;
const SHEEN_PER_PITCH = 2.2;

/**
 * Draws a blank CD-R in `host`. Null where WebGL 2 isn't available. It draws
 * only when something changes, and every frame while it spins.
 */
export function mountCdScene(
  host: HTMLElement,
  {
    accent,
    reduceMotion,
    state,
    onLost,
  }: {
    /** Any CSS colour. */
    accent: string;
    reduceMotion: boolean;
    state: CdSceneState;
    onLost: () => void;
  },
): CdScene | null {
  const stage = stages.take();
  if (!stage) return null;
  const { materials } = stage;
  let { spinning, written } = state;
  let shown = written;
  let angle = 0;
  let speed = 0;
  /** How hard it slows down, to stop upright; 0 until it starts to. */
  let braking = 0;

  const label = createCanvas();
  const texture = asTexture(label);
  const paint = () => {
    paintLabel(label, accent, shown);
    texture.needsUpdate = true;
  };
  paint();
  materials.label.map = texture;

  const { object, disc, sheens } = buildCd(materials);

  const animate = (_now: number, seconds: number, approach: Approach) => {
    if (shown !== written) {
      shown = approach(shown, written, WRITTEN_FOLLOW);
      paint();
    }
    if (reduceMotion) return true;
    if (spinning) {
      braking = 0;
      speed = approach(speed, SPIN, SPIN_UP);
      angle = (angle + speed * seconds) % (Math.PI * 2);
      return false;
    }
    if (angle === 0) return true;
    if (braking === 0) {
      // On round to upright, with at least half a turn to slow down in.
      if (angle > Math.PI) angle -= Math.PI * 2;
      speed = Math.max(speed, SLOWEST_STOP);
      braking = speed ** 2 / (2 * (Math.PI * 2 - angle));
    }
    speed = Math.sqrt(2 * braking * (Math.PI * 2 - angle));
    angle += speed * seconds;
    if (Math.PI * 2 - angle < 0.002) {
      angle = 0;
      speed = 0;
      braking = 0;
    }
    return angle === 0;
  };

  const table = mountTurntable(host, {
    stage,
    object,
    size: FRAME,
    rest: REST,
    enter: ENTER,
    reduceMotion,
    animate,
    draw: ({ yaw, pitch }) => {
      disc.rotation.z = -angle;
      const swing = yaw * SHEEN_PER_YAW + pitch * SHEEN_PER_PITCH;
      for (const sheen of sheens) sheen.rotation.z = swing;
    },
    onLost,
    onDisposed: () => {
      materials.label.map = null;
      texture.dispose();
      stages.giveBack(stage);
    },
  });

  return {
    update(next) {
      spinning = next.spinning;
      // A new disc is clean at once; the laser's work is eased.
      if (next.written < shown || !table.isReady()) {
        shown = next.written;
        paint();
      }
      written = next.written;
      table.turn();
    },
    dispose: table.dispose,
  };
}

const stages = createStagePool(createMaterials, (materials) => {
  materials.edge.matcap?.dispose();
  materials.data.map?.dispose();
  materials.sheen.map?.dispose();
  materials.print.map?.dispose();
  materials.dataSheen.map?.dispose();
});

/** Simple ones, which compile fast and are cheap to draw. */
function createMaterials() {
  const painted = (paint: ((canvas: HTMLCanvasElement) => void) | null) => {
    let map: CanvasTexture | null = null;
    if (paint) {
      const canvas = createCanvas();
      paint(canvas);
      map = asTexture(canvas);
    }
    return new MeshBasicMaterial({ map, toneMapped: false, transparent: true });
  };
  const blank = asTexture(createCanvas());
  const label = painted(null);
  // So the shader that's compiled is the one with a texture.
  label.map = blank;
  return {
    label,
    print: painted(paintPrint),
    data: painted(paintData),
    sheen: painted((canvas) => paintSheen(canvas, 0.42)),
    dataSheen: painted((canvas) => paintSheen(canvas, 0.85)),
    edge: new MeshMatcapMaterial({
      matcap: studioLight(),
      color: "#cfd3da",
      transparent: true,
      opacity: 0.8,
    }),
  };
}

function buildCd({
  label,
  print,
  data,
  sheen,
  dataSheen,
  edge,
}: ReturnType<typeof createMaterials>) {
  const object = new Group();
  const disc = new Group();
  object.add(disc);
  const face = THICKNESS / 2;
  const ring = (material: MeshBasicMaterial, z: number, order: number) => {
    const mesh = new Mesh(new RingGeometry(HOLE, OUTER, 128, 1), material);
    if (z < 0) mesh.geometry.rotateY(Math.PI);
    mesh.position.z = z;
    mesh.renderOrder = order;
    return mesh;
  };
  disc.add(
    ring(label, face, 1),
    ring(data, -face, 1),
    // Ink, so over the sheen.
    ring(print, face + 0.1, 3),
  );
  for (const radius of [OUTER, HOLE]) {
    const wall = new CylinderGeometry(radius, radius, THICKNESS, 128, 1, true);
    wall.rotateX(Math.PI / 2);
    // The hole's wall is seen from inside it.
    if (radius === HOLE) wall.scale(-1, 1, 1);
    disc.add(new Mesh(wall, edge));
  }
  const sheens = [
    ring(sheen, face + 0.05, 2),
    ring(dataSheen, -face - 0.05, 2),
  ];
  object.add(...sheens);
  return { object, disc, sheens };
}

function createCanvas(): HTMLCanvasElement {
  const canvas = document.createElement("canvas");
  canvas.width = canvas.height = TEXTURE_SIZE;
  return canvas;
}

function asTexture(canvas: HTMLCanvasElement): CanvasTexture {
  const texture = new CanvasTexture(canvas);
  texture.colorSpace = SRGBColorSpace;
  texture.anisotropy = 8;
  return texture;
}

/** A context measured in millimetres from the disc's centre, cleared. */
function discContext(
  canvas: HTMLCanvasElement,
): CanvasRenderingContext2D | null {
  const ctx = canvas.getContext("2d");
  if (!ctx) return null;
  ctx.setTransform(1, 0, 0, 1, 0, 0);
  ctx.clearRect(0, 0, TEXTURE_SIZE, TEXTURE_SIZE);
  ctx.setTransform(PX, 0, 0, PX, TEXTURE_SIZE / 2, TEXTURE_SIZE / 2);
  return ctx;
}

function band(
  ctx: CanvasRenderingContext2D,
  from: number,
  to: number,
  fill: string | CanvasGradient,
) {
  ctx.fillStyle = fill;
  ctx.beginPath();
  ctx.arc(0, 0, to, 0, Math.PI * 2);
  ctx.arc(0, 0, from, 0, Math.PI * 2, true);
  ctx.fill();
}

function circle(
  ctx: CanvasRenderingContext2D,
  radius: number,
  width: number,
  color: string,
) {
  ctx.lineWidth = width;
  ctx.strokeStyle = color;
  ctx.beginPath();
  ctx.arc(0, 0, radius, 0, Math.PI * 2);
  ctx.stroke();
}

/** The clear plastic in the middle, with the ridge that keeps stacked discs apart. */
function paintHub(ctx: CanvasRenderingContext2D) {
  band(ctx, HOLE, HUB, "rgb(214 220 230 / 34%)");
  circle(ctx, STACKING_RING, 0.7, "rgb(255 255 255 / 55%)");
  circle(ctx, HOLE + 0.4, 0.8, "rgb(255 255 255 / 60%)");
}

/** The top: bare silver, with the accent as far out as the laser has got. */
function paintLabel(
  canvas: HTMLCanvasElement,
  accent: string,
  written: number,
) {
  const ctx = discContext(canvas);
  if (!ctx) return;
  paintHub(ctx);
  const silver = ctx.createRadialGradient(0, 0, HUB, 0, 0, OUTER);
  silver.addColorStop(0, "#b4b8c0");
  silver.addColorStop(0.5, "#c6cad1");
  silver.addColorStop(1, "#b9bdc6");
  band(ctx, HUB, OUTER, silver);
  circle(ctx, HUB + 0.3, 0.6, "rgb(255 255 255 / 70%)");
  circle(ctx, DATA_START - 1.2, 0.35, "rgb(60 64 74 / 35%)");
  circle(ctx, OUTER - 0.9, 0.35, "rgb(60 64 74 / 30%)");

  if (written > 0) {
    const reach = DATA_START + (DATA_END - DATA_START) * Math.min(written, 1);
    ctx.save();
    ctx.globalAlpha = 0.62;
    band(ctx, DATA_START, reach, accent);
    ctx.restore();
    if (written < 1) circle(ctx, reach, 0.9, "#fff");
  }
}

/** What a plain CD-R has printed on it. */
function paintPrint(canvas: HTMLCanvasElement) {
  const ctx = discContext(canvas);
  if (!ctx) return;
  ctx.fillStyle = "rgb(38 41 50 / 82%)";
  ctx.textAlign = "center";
  ctx.textBaseline = "middle";
  ctx.font = "800 11px system-ui, sans-serif";
  ctx.fillText("CD-R", 0, -39);
  ctx.font = "600 4.2px system-ui, sans-serif";
  ctx.fillText("700 MB  ·  80 min", 0, 33);
  ctx.strokeStyle = "rgb(38 41 50 / 45%)";
  ctx.lineWidth = 0.4;
  for (const [y, half] of [
    [42, 30],
    [49, 21],
  ]) {
    ctx.beginPath();
    ctx.moveTo(-half, y);
    ctx.lineTo(half, y);
    ctx.stroke();
  }
}

/** The side the laser reads, tinted by its dye. */
function paintData(canvas: HTMLCanvasElement) {
  const ctx = discContext(canvas);
  if (!ctx) return;
  paintHub(ctx);
  const dye = ctx.createRadialGradient(0, 0, HUB, 0, 0, OUTER);
  dye.addColorStop(0, "#8fa3a6");
  dye.addColorStop(0.15, "#86a39c");
  dye.addColorStop(1, "#9db4b6");
  band(ctx, HUB, OUTER, dye);
  circle(ctx, DATA_START - 1.2, 0.5, "rgb(30 50 50 / 35%)");
  circle(ctx, DATA_END, 0.4, "rgb(30 50 50 / 30%)");
}

/** Light off the grooves: two bright wedges that split into colours either side. */
function paintSheen(canvas: HTMLCanvasElement, colors: number) {
  const ctx = discContext(canvas);
  if (!ctx) return;
  const sheen = ctx.createConicGradient(-Math.PI * 0.32, 0, 0);
  // Across half the disc; the other half mirrors it.
  const stops: [number, string, number][] = [
    [0, "255 255 255", 0.9],
    [0.022, "255 255 255", 0.5],
    [0.045, "255 120 130", colors * 0.9],
    [0.065, "255 214 110", colors],
    [0.087, "120 235 150", colors * 0.9],
    [0.112, "100 180 255", colors * 0.8],
    [0.14, "180 120 255", colors * 0.5],
    [0.19, "180 120 255", 0],
  ];
  for (const half of [0, 0.5]) {
    for (const [at, rgb, alpha] of stops) {
      const color = `rgb(${rgb} / ${alpha})`;
      sheen.addColorStop(half + at, color);
      sheen.addColorStop(half + 0.5 - at, color);
    }
  }
  band(ctx, HUB, OUTER - 0.4, sheen);
}
