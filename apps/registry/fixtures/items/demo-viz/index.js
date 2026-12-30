/**
 * Bars VizRenderer — pack-shipped WebGL module.
 * Solid album-colored columns. Levels come from the same meter as Pixels:
 * musical bands, a running loudness ceiling, and a beat onset. They are
 * measured on the CPU; one full-screen shader draws the backdrop and bars.
 * Contract: export create({ canvas }) → { render(frame), resize, dispose }
 */

const BAR_COUNT = 32;

/** Seconds for one rise to travel across the bars. */
const IDLE_POP_PERIOD = 3.4;
/** How much of the row lifts together, as a fraction of the bar count. */
const IDLE_POP_WIDTH = 0.18;
/** Peak of a resting rise. Kept short of a real bar so it doesn't read as playback. */
const IDLE_POP_AMP = 0.28;
const IDLE_POP_BASE = 0.04;

/** Host analyser bytes span this many dB (minDecibels −100 → maxDecibels −30). */
const ANALYSER_DB_RANGE = 70;
/** Bands stop around 14 kHz; above that most masters are empty air. */
const MUSICAL_BIN_RATIO = 0.62;
/** Classic analyzer treble lift so cymbals can stand next to the kick. */
const LIFT_DB_PER_OCTAVE = 1.75;
/**
 * Visible range below the running ceiling, as a fraction of the analyser
 * scale (~25 dB). Wider keeps loud passages from sitting at full height.
 */
const DYNAMIC_WINDOW = 0.36;
/** How fast the auto-gain ceiling relaxes after a loud passage, per second. */
const CEILING_RELEASE_PER_SEC = 0.08;
/**
 * A band at the ceiling rests here (0–1). Headroom above it is reserved
 * for the beat, so a hit rises without every loud bar pinning at full.
 */
const LEVEL_WEIGHT = 0.65;
const ONSET_PUNCH = 0.65;
/** Above this height, extra loudness is compressed so bars don't pin. */
const LEVEL_KNEE = 0.8;
const LEVEL_KNEE_SLOPE = 0.55;
/** Per-band moving average the onset is measured against. */
const ONSET_AVERAGE_MS = 600;
/** Bar drop speed, in full heights per second. */
const BAR_FALL_PER_SEC = 1.8;
/** Playback takes over from the resting rises, then settles back on pause. */
const PRESENCE_IN_MS = 280;
const PRESENCE_OUT_MS = 640;

const MAX_STOPS = 8;
const FALLBACK = [0x88 / 255, 0x88 / 255, 0x88 / 255];

const VERTEX = `#version 300 es
in vec2 aPos;
void main() { gl_Position = vec4(aPos, 0.0, 1.0); }
`;

const FRAGMENT = `#version 300 es
precision highp float;
precision highp int;
uniform vec2 uSize;   // CSS px
uniform vec2 uPixels; // backing-store px
uniform vec3 uWash[${MAX_STOPS}];
uniform int uWashCount;
uniform vec3 uPaint[${MAX_STOPS}];
uniform int uPaintCount;
uniform float uLevels[${BAR_COUNT}];
uniform float uAlpha;
uniform int uDraw; // 0: backdrop only
out vec4 outColor;

vec3 ramp(vec3 stops[${MAX_STOPS}], int count, float t) {
  if (count <= 1) return stops[0];
  float f = clamp(t, 0.0, 1.0) * float(count - 1);
  int i = min(int(floor(f)), count - 2);
  return mix(stops[i], stops[i + 1], f - float(i));
}

// Black, a faint wash of the palette, deepest at the bottom.
vec3 backdrop(vec2 uv) {
  if (uWashCount == 0) return vec3(0.0);
  return ramp(uWash, uWashCount, uv.x) * 0.26 * (1.0 - 0.6 * (1.0 - uv.y));
}

void main() {
  vec2 px = vec2(gl_FragCoord.x, uPixels.y - gl_FragCoord.y);
  vec3 color = backdrop(px / uPixels);
  if (uDraw == 1) {
    vec2 scale = uPixels / uSize;
    float slot = uSize.x / float(${BAR_COUNT});
    float gap = max(1.0, slot * 0.18);
    int bar = clamp(int(px.x / (slot * scale.x)), 0, ${BAR_COUNT - 1});
    // Coverage of this pixel by the bar, so edges between pixels stay soft.
    float left = (float(bar) * slot + gap * 0.5) * scale.x;
    float right = left + (slot - gap) * scale.x;
    float top = uPixels.y - uLevels[bar] * 0.92 * uPixels.y;
    float across = clamp(min(px.x + 0.5, right) - max(px.x - 0.5, left), 0.0, 1.0);
    float along = clamp(px.y + 0.5 - top, 0.0, 1.0);
    vec3 paint = ramp(uPaint, uPaintCount, float(bar) / float(${BAR_COUNT - 1}));
    color = mix(color, paint, across * along * uAlpha);
  }
  outColor = vec4(color, 1.0);
}
`;

/** "#rgb", "#rrggbb", "rgb()" or "rgba()" to 0..1, or null. */
function parseColor(text) {
  if (typeof text !== "string") return null;
  const s = text.trim();
  let m = /^#([0-9a-f]{3})$/i.exec(s);
  if (m) return [...m[1]].map((c) => parseInt(c + c, 16) / 255);
  m = /^#([0-9a-f]{6})([0-9a-f]{2})?$/i.exec(s);
  if (m) return [0, 2, 4].map((i) => parseInt(m[1].slice(i, i + 2), 16) / 255);
  m = /^rgba?\(\s*([\d.]+)[\s,]+([\d.]+)[\s,]+([\d.]+)/i.exec(s);
  if (m) return [m[1], m[2], m[3]].map((v) => Math.min(255, Number(v)) / 255);
  return null;
}

function stopsOf(colors) {
  return (colors || []).map(parseColor).filter(Boolean).slice(0, MAX_STOPS);
}

/** A soft rise that travels across the row, with a quieter one opposite it. */
function idlePopValue(time, index, count) {
  const x = index / Math.max(count - 1, 1);
  const bump = (center) => {
    let distance = Math.abs(x - center);
    distance = Math.min(distance, 1 - distance);
    const t = distance / IDLE_POP_WIDTH;
    if (t >= 1) return 0;
    return 0.5 + 0.5 * Math.cos(Math.PI * t);
  };
  const travel = (time / IDLE_POP_PERIOD) % 1;
  const rise = bump(travel) + bump((travel + 0.5) % 1) * 0.42;
  return IDLE_POP_BASE + IDLE_POP_AMP * Math.min(1, rise);
}

/**
 * Log-spaced band edges that always advance at least one bin, so the low
 * bars don't duplicate the same coarse bass bin.
 */
function bandEdges(binCount, columns) {
  const maxBin = Math.max(columns, Math.ceil((binCount - 1) * MUSICAL_BIN_RATIO));
  const edges = [0];
  for (let i = 1; i <= columns; i++) {
    const ideal = Math.round(Math.pow(maxBin, i / columns));
    const lo = edges[i - 1] + 1;
    const hi = maxBin - (columns - i);
    edges.push(Math.max(lo, Math.min(hi, ideal)));
  }
  return edges;
}

function shapeLevel(steady, onset) {
  const raised = Math.max(0, steady * LEVEL_WEIGHT + onset * ONSET_PUNCH);
  if (raised < LEVEL_KNEE) return raised;
  return Math.min(1, LEVEL_KNEE + (raised - LEVEL_KNEE) * LEVEL_KNEE_SLOPE);
}

function createMeter() {
  let binCount = 0;
  let columns = 0;
  let edges = [];
  let lift = [];
  let average = [];
  let level = [];
  let ceiling = 0;
  /** False until this bar count has seen a non-silent frame, so the first one is not a hit. */
  let primed = false;

  function configure(nextBinCount, nextColumns) {
    if (nextBinCount === binCount && nextColumns === columns) return;
    binCount = nextBinCount;
    columns = nextColumns;
    edges = bandEdges(binCount, columns);
    lift = [];
    for (let i = 0; i < columns; i++) {
      const center = Math.max(1, (edges[i] + edges[i + 1]) / 2);
      lift.push((Math.log2(center) * LIFT_DB_PER_OCTAVE) / ANALYSER_DB_RANGE);
    }
    average = new Array(columns).fill(0);
    level = new Array(columns).fill(0);
    primed = false;
  }

  return function measure(data, nextColumns, dt) {
    configure(data.length, nextColumns);
    const bands = new Array(columns);
    let frameMax = 0;
    for (let i = 0; i < columns; i++) {
      const i0 = Math.min(binCount - 1, edges[i]);
      const i1 = Math.min(binCount - 1, Math.max(i0, edges[i + 1] - 1));
      let peak = 0;
      for (let b = i0; b <= i1; b++) {
        const value = data[b] ?? 0;
        if (value > peak) peak = value;
      }
      bands[i] = peak > 0 ? peak + lift[i] : 0;
      if (bands[i] > frameMax) frameMax = bands[i];
    }

    if (!primed) {
      // Wait for real signal: priming on a silent frame seeds the onset
      // average at zero, so the first audible frame reads as a huge hit.
      if (frameMax === 0) return level;
      ceiling = Math.max(frameMax, DYNAMIC_WINDOW);
      const floor = ceiling - DYNAMIC_WINDOW;
      for (let i = 0; i < columns; i++) {
        average[i] = bands[i];
        const steady = (bands[i] - floor) / DYNAMIC_WINDOW;
        level[i] = shapeLevel(steady, 0);
      }
      primed = true;
      return level;
    }

    const seconds = dt / 1000;
    ceiling =
      frameMax > ceiling
        ? frameMax
        : Math.max(frameMax, ceiling - CEILING_RELEASE_PER_SEC * seconds);
    const floor = ceiling - DYNAMIC_WINDOW;
    const blend = 1 - Math.exp(-dt / ONSET_AVERAGE_MS);

    for (let i = 0; i < columns; i++) {
      const value = bands[i];
      const steady = (value - floor) / DYNAMIC_WINDOW;
      const onset = Math.max(0, value - average[i]) / DYNAMIC_WINDOW;
      average[i] += (value - average[i]) * blend;
      const target = shapeLevel(steady, onset);
      level[i] =
        target >= level[i]
          ? target
          : Math.max(target, level[i] - BAR_FALL_PER_SEC * seconds);
    }
    return level;
  };
}

/**
 * A full-screen pass: one triangle that covers the canvas. Every uniform is
 * looked up by name into `u`.
 */
function createPass(gl, fragment) {
  const compile = (type, source) => {
    const shader = gl.createShader(type);
    gl.shaderSource(shader, source);
    gl.compileShader(shader);
    if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS) && !gl.isContextLost()) {
      throw new Error("bars shader: " + gl.getShaderInfoLog(shader));
    }
    return shader;
  };
  const program = gl.createProgram();
  const vs = compile(gl.VERTEX_SHADER, VERTEX);
  const fs = compile(gl.FRAGMENT_SHADER, fragment);
  gl.attachShader(program, vs);
  gl.attachShader(program, fs);
  gl.linkProgram(program);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS) && !gl.isContextLost()) {
    throw new Error("bars program: " + gl.getProgramInfoLog(program));
  }
  gl.useProgram(program);

  const u = {};
  const uniforms = gl.getProgramParameter(program, gl.ACTIVE_UNIFORMS) ?? 0;
  for (let i = 0; i < uniforms; i++) {
    const name = gl.getActiveUniform(program, i).name;
    u[name.replace("[0]", "")] = gl.getUniformLocation(program, name);
  }

  const buffer = gl.createBuffer();
  gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);
  const vao = gl.createVertexArray();
  gl.bindVertexArray(vao);
  const aPos = gl.getAttribLocation(program, "aPos");
  gl.enableVertexAttribArray(aPos);
  gl.vertexAttribPointer(aPos, 2, gl.FLOAT, false, 0, 0);

  const stops = new Float32Array(MAX_STOPS * 3);
  return {
    u,
    setStops(location, countLocation, colors) {
      colors.forEach((c, i) => stops.set(c, i * 3));
      gl.uniform3fv(location, stops);
      gl.uniform1i(countLocation, colors.length);
    },
    draw() {
      gl.drawArrays(gl.TRIANGLES, 0, 3);
    },
    dispose() {
      gl.deleteBuffer(buffer);
      gl.deleteVertexArray(vao);
      gl.deleteProgram(program);
      gl.deleteShader(vs);
      gl.deleteShader(fs);
    },
  };
}

export function create({ canvas }) {
  const gl = canvas.getContext("webgl2", {
    alpha: false,
    antialias: false,
    depth: false,
    stencil: false,
    // Needed so transferToImageBitmap captures the frame in the sandbox worker.
    preserveDrawingBuffer: true,
  });
  if (!gl) throw new Error("bars needs WebGL 2");
  const pass = createPass(gl, FRAGMENT);
  const { u } = pass;

  let idlePhase = 0;
  /** -1 until the first frame, so a still snapshot starts in the right pose. */
  let presence = -1;
  /** Last live column heights, held while playback settles into the resting rises. */
  let liveHold = new Array(BAR_COUNT).fill(0);
  const levels = new Float32Array(BAR_COUNT);
  const measure = createMeter();

  function stepPresence(playing, dt, reducedMotion) {
    const target = playing ? 1 : 0;
    if (presence < 0 || reducedMotion) {
      presence = target;
      return presence;
    }
    const ms = playing ? PRESENCE_IN_MS : PRESENCE_OUT_MS;
    presence += (target - presence) * (1 - Math.exp(-dt / ms));
    return presence;
  }

  return {
    // The runtime sizes the canvas; each frame reads it.
    resize() {},

    render(frame) {
      if (gl.isContextLost()) return;
      const { width, height } = frame.size;
      const dt = Math.max(0, Math.min(64, frame.time.deltaMs || 0));
      gl.viewport(0, 0, canvas.width, canvas.height);
      gl.uniform2f(u.uSize, width, height);
      gl.uniform2f(u.uPixels, canvas.width, canvas.height);
      const colors = stopsOf(frame.trackMetadata.artColors);
      const accent = stopsOf([frame.theme?.tokens?.["color-accent"]]);
      pass.setStops(u.uWash, u.uWashCount, colors.length > 0 ? colors : accent);

      const playing =
        frame.audio.isPlaying && frame.audio.frequencies.length > 0;
      if (frame.audio.isPlaying && !playing) {
        // Playing with nothing to read yet: the backdrop alone.
        gl.uniform1i(u.uDraw, 0);
        pass.draw();
        return;
      }

      if (playing) {
        liveHold = measure(frame.audio.frequencies, BAR_COUNT, dt).slice();
      }
      const amount = stepPresence(
        playing,
        dt,
        frame.flags.reducedMotion === true,
      );
      idlePhase += dt / 1000;
      for (let i = 0; i < BAR_COUNT; i++) {
        const idle = idlePopValue(idlePhase, i, BAR_COUNT);
        levels[i] = liveHold[i] * amount + idle * (1 - amount);
      }

      gl.uniform1i(u.uDraw, 1);
      gl.uniform1fv(u.uLevels, levels);
      gl.uniform1f(u.uAlpha, 0.45 + 0.55 * amount);
      pass.setStops(u.uPaint, u.uPaintCount, colors.length > 0 ? colors : [FALLBACK]);
      pass.draw();
    },

    dispose() {
      pass.dispose();
    },
  };
}
