import {
  Color,
  DataTexture,
  DataUtils,
  HalfFloatType,
  LinearFilter,
  Object3D,
  RGBAFormat,
  Vector3,
  type Vector3Tuple,
} from "three";

/** Softly lit panels in a dark room, for the metal to reflect. */
const PANELS: {
  at: Vector3Tuple;
  size: [number, number];
  light: number;
}[] = [
  { at: [-5, 3, 4], size: [3, 7], light: 7 },
  { at: [5, 1, 3], size: [1.2, 8], light: 9 },
  { at: [0, 7, 0], size: [8, 4], light: 1.2 },
  { at: [4, 3, -5], size: [2, 6], light: 4 },
  // What each side edge reflects when it's turned to show.
  { at: [-6, 0, -1], size: [3, 8], light: 1.8 },
  { at: [6, 0, -1], size: [3, 8], light: 1.8 },
];
const ROOM = "#4a4c58";
/** How rough brushed metal is. */
const METAL = 0.38;
const SIZE = 32;
const SAMPLES = 64;

/**
 * How a surface lit by the panels looks facing each way, as a matcap.
 * Metal reflects them; matte only takes in the light they give, so it has
 * no highlights at all.
 * The lights and camera never move, so it's worked out once here: an
 * environment map would look the same, but its shaders take most of a second
 * to compile the first time.
 */
export function studioLight(finish: "metal" | "matte" = "metal"): DataTexture {
  const matte = finish === "matte";
  const panels = PANELS.map(({ at, size, light }) => {
    const panel = new Object3D();
    panel.position.set(...at);
    panel.lookAt(0, 0, 0);
    const across = new Vector3();
    const up = new Vector3();
    const facing = new Vector3();
    panel.updateMatrix();
    panel.matrix.extractBasis(across, up, facing);
    const center = panel.position;
    return {
      across,
      up,
      center,
      facing,
      away: center.dot(facing),
      size,
      light,
    };
  });
  const room = new Color(ROOM);
  const spread = METAL ** 4;

  const normal = new Vector3();
  const side = new Vector3();
  const over = new Vector3();
  const half = new Vector3();
  const ray = new Vector3();
  const view = new Vector3(0, 0, 1);
  const data = new Uint16Array(SIZE * SIZE * 4);
  for (let i = 0; i < SIZE * SIZE; i++) {
    const x = (((i % SIZE) + 0.5) / SIZE) * 2 - 1;
    const y = ((Math.floor(i / SIZE) + 0.5) / SIZE) * 2 - 1;
    const r = Math.hypot(x, y);
    // Past the rim, what's at the rim.
    const scale = r > 0.99 ? 0.99 / r : 1;
    normal.set(x * scale, y * scale, 0);
    normal.z = Math.sqrt(1 - normal.lengthSq());
    side.set(0, 1, 0).cross(normal).normalize();
    over.crossVectors(normal, side);
    if (matte) {
      write(data, i, diffuse(normal, panels, room));
      continue;
    }

    let panelLight = 0;
    let roomLight = 0;
    let weight = 0;
    for (let s = 0; s < SAMPLES; s++) {
      // Spread evenly over the GGX lobe.
      const u = (s + 0.5) / SAMPLES;
      const angle = s * 2.399963;
      const cos = Math.sqrt((1 - u) / (1 + (spread - 1) * u));
      const sin = Math.sqrt(1 - cos * cos);
      half
        .copy(normal)
        .multiplyScalar(cos)
        .addScaledVector(side, sin * Math.cos(angle))
        .addScaledVector(over, sin * Math.sin(angle));
      ray
        .copy(half)
        .multiplyScalar(2 * half.dot(view))
        .sub(view);
      const lit = ray.dot(normal);
      if (lit <= 0) continue;
      weight += lit;

      let nearest = Infinity;
      let light = 0;
      for (const panel of panels) {
        const distance = panel.away / ray.dot(panel.facing);
        if (!(distance > 0 && distance < nearest)) continue;
        half.copy(ray).multiplyScalar(distance).sub(panel.center);
        if (Math.abs(half.dot(panel.across)) > panel.size[0] / 2) continue;
        if (Math.abs(half.dot(panel.up)) > panel.size[1] / 2) continue;
        nearest = distance;
        light = panel.light;
      }
      if (light > 0) panelLight += light * lit;
      else roomLight += lit;
    }
    write(
      data,
      i,
      [room.r, room.g, room.b].map(
        (channel) => (panelLight + channel * roomLight) / weight,
      ),
    );
  }
  const texture = new DataTexture(data, SIZE, SIZE, RGBAFormat, HalfFloatType);
  texture.minFilter = LinearFilter;
  texture.magFilter = LinearFilter;
  texture.needsUpdate = true;
  return texture;
}

/**
 * The light falling on a surface facing `normal`. Seen from the device the
 * panels are small, so each counts as a point as bright as its whole area:
 * smooth, where sampling them would leave blotches that read as shine.
 */
function diffuse(
  normal: Vector3,
  panels: { center: Vector3; size: [number, number]; light: number }[],
  room: Color,
): number[] {
  let panelLight = 0;
  let covered = 0;
  for (const { center, size, light } of panels) {
    const distance = center.lengthSq();
    const facing = Math.max(0, normal.dot(center) / Math.sqrt(distance));
    const share = (size[0] * size[1] * facing) / distance / Math.PI;
    panelLight += light * share;
    covered += share;
  }
  const rest = Math.max(0, 1 - covered);
  return [room.r, room.g, room.b].map((channel) => panelLight + channel * rest);
}

function write(data: Uint16Array, pixel: number, color: number[]) {
  for (let c = 0; c < 4; c++) {
    data[pixel * 4 + c] = DataUtils.toHalfFloat(color[c] ?? 1);
  }
}
