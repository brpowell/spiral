/**
 * Pixels VizRenderer — stereo-style block meter, pack-shipped WebGL module.
 * Album palette runs bottom to top, stacked blocks over faint unlit cells,
 * and a peak block that holds, then drops under gravity. Levels and peaks are
 * stepped on the CPU; one full-screen shader draws the backdrop and blocks.
 * Contract: export create({ canvas }) → { render(frame), resize, dispose }
 */

const BAR_COUNT = 32;

// Phase per second (0.00032 per frame at 60 fps). Time-based so the idle wave
// keeps its speed when the frame rate varies with viewport size.
const IDLE_SPEED_PER_SECOND = 0.0192;
const IDLE_WAVE_FREQ = 180;
const IDLE_WAVE_SPREAD = 0.22;
const IDLE_WAVE_AMP = 0.22;
const IDLE_WAVE_BASE = 0.1;

/** Host analyser bytes span this many dB (minDecibels −100 → maxDecibels −30). */
const ANALYSER_DB_RANGE = 70;
/** Bands stop around 14 kHz; above that most masters are empty air. */
const MUSICAL_BIN_RATIO = 0.62;
/** Classic analyzer treble lift so cymbals can stand next to the kick. */
const LIFT_DB_PER_OCTAVE = 1.75;
/**
 * Visible range below the running ceiling, as a fraction of the analyser
 * scale (~25 dB). Wider keeps loud passages from sitting on the top row.
 */
const DYNAMIC_WINDOW = 0.36;
/** How fast the auto-gain ceiling relaxes after a loud passage, per second. */
const CEILING_RELEASE_PER_SEC = 0.08;
/**
 * A band at the ceiling rests here (0–1). Headroom above it is reserved
 * for the beat, so a hit rises without every loud column pinning at full.
 */
const LEVEL_WEIGHT = 0.65;
const ONSET_PUNCH = 0.65;
/** Above this height, extra loudness is compressed so columns don't pin. */
const LEVEL_KNEE = 0.8;
const LEVEL_KNEE_SLOPE = 0.55;
/** Per-band moving average the onset is measured against. */
const ONSET_AVERAGE_MS = 600;
/** Lit stack drop speed, in full heights per second. */
const BAR_FALL_PER_SEC = 1.8;
/** Playback takes over from the resting wave, then settles back on pause. */
const PRESENCE_IN_MS = 280;
const PRESENCE_OUT_MS = 640;
const PEAK_HOLD_MS = 400;
/** Peak block acceleration once its hold ends, in full heights per second². */
const PEAK_GRAVITY = 3.2;
const UNLIT_ALPHA = 0.08;

const GRID_ROWS_SHORT = 8;
const GRID_FINE_AFTER = 360;
const MAX_ROWS = 28;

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
uniform ivec2 uGrid;               // columns, rows
uniform ivec2 uStack[${BAR_COUNT}]; // per column: lit blocks, peak block (or -1)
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
    // Up from the bottom left, in CSS px.
    vec2 p = vec2(px.x, uPixels.y - px.y) * (uSize / uPixels);
    vec2 cell = uSize / vec2(uGrid);
    ivec2 at = clamp(ivec2(p / cell), ivec2(0), uGrid - 1);
    vec2 block = cell - max(vec2(1.0), cell * 0.2);
    float radius = min(1.5, min(block.x, block.y) * 0.22);
    vec2 q = abs(p - (vec2(at) + 0.5) * cell) - block * 0.5 + radius;
    float d = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - radius;
    float cover = clamp(0.5 - d * uPixels.y / uSize.y, 0.0, 1.0);

    ivec2 stack = uStack[at.x];
    float alpha = at.y < stack.x || at.y == stack.y ? uAlpha : float(${UNLIT_ALPHA});
    vec3 paint = ramp(uPaint, uPaintCount, float(at.y) / float(uGrid.y - 1));
    color = mix(color, paint, cover * alpha);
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

function idleWaveValue(phase, index, count) {
  const spread = (index / Math.max(count - 1, 1)) * IDLE_WAVE_SPREAD * count;
  return (
    (Math.sin(phase * IDLE_WAVE_FREQ + spread) + 1) * 0.5 * IDLE_WAVE_AMP +
    IDLE_WAVE_BASE
  );
}

/**
 * Log-spaced band edges that always advance at least one bin, so the low
 * columns don't duplicate the same coarse bass bin.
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
  /** False until this grid has seen a frame, so the first one is not a hit. */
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
    // A new column count has no per-band history. Priming skips the onset
    // kick, which otherwise reads the whole frame as one enormous beat.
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

function litRows(level, rows) {
  if (level <= 0.04 || rows <= 0) return 0;
  return Math.max(1, Math.min(rows, Math.round(level * rows)));
}

/**
 * Short surfaces (mini slot, picker card, and the card's still snapshot)
 * share one row count, so the same shape gets the same grid even when the
 * pixel size differs. Taller surfaces step up so an expanded view stays fine.
 */
function blockGrid(width, height) {
  const rows =
    height < GRID_FINE_AFTER
      ? GRID_ROWS_SHORT
      : Math.min(MAX_ROWS, Math.round(height / 18));
  const columns = Math.max(
    8,
    Math.min(BAR_COUNT, Math.round((rows * width) / Math.max(height, 1))),
  );
  return { columns, rows };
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
      throw new Error("pixels shader: " + gl.getShaderInfoLog(shader));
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
    throw new Error("pixels program: " + gl.getProgramInfoLog(program));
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
  if (!gl) throw new Error("pixels needs WebGL 2");
  const pass = createPass(gl, FRAGMENT);
  const { u } = pass;

  let idlePhase = 0;
  /** -1 until the first frame, so a still snapshot starts in the right pose. */
  let presence = -1;
  /** Last live column heights, held while playback settles into the resting wave. */
  let liveHold = [];
  const stack = new Int32Array(BAR_COUNT * 2);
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

  /** @type {number[]} */
  let peaks = [];
  /** @type {number[]} */
  let holdMs = [];
  /** @type {number[]} */
  let peakVelocity = [];

  function syncPeaks(count) {
    if (peaks.length === count) return;
    peaks = new Array(count).fill(0);
    holdMs = new Array(count).fill(0);
    peakVelocity = new Array(count).fill(0);
  }

  function stepPeaks(levels, dt, reducedMotion) {
    const seconds = dt / 1000;
    for (let i = 0; i < levels.length; i++) {
      const level = levels[i] ?? 0;
      if (reducedMotion || level >= peaks[i]) {
        peaks[i] = level;
        holdMs[i] = reducedMotion ? 0 : PEAK_HOLD_MS;
        peakVelocity[i] = 0;
      } else if (holdMs[i] > 0) {
        holdMs[i] = Math.max(0, holdMs[i] - dt);
      } else {
        peakVelocity[i] += PEAK_GRAVITY * seconds;
        peaks[i] = Math.max(level, peaks[i] - peakVelocity[i] * seconds);
      }
    }
  }

  return {
    // The runtime sizes the canvas; each frame reads it.
    resize() {},

    render(frame) {
      if (gl.isContextLost()) return;
      const { width, height } = frame.size;
      const dt = Math.max(0, Math.min(64, frame.time.deltaMs || 0));
      const { columns, rows } = blockGrid(width, height);
      gl.viewport(0, 0, canvas.width, canvas.height);
      gl.uniform2f(u.uSize, width, height);
      gl.uniform2f(u.uPixels, canvas.width, canvas.height);
      const colors = stopsOf(frame.trackMetadata.artColors);
      const accent = stopsOf([frame.theme?.tokens?.["color-accent"]]);
      pass.setStops(u.uWash, u.uWashCount, colors.length > 0 ? colors : accent);
      syncPeaks(columns);

      const playing =
        frame.audio.isPlaying && frame.audio.frequencies.length > 0;
      if (frame.audio.isPlaying && !playing) {
        // Playing with nothing to read yet: the backdrop alone.
        gl.uniform1i(u.uDraw, 0);
        pass.draw();
        return;
      }

      if (playing) {
        liveHold = measure(frame.audio.frequencies, columns, dt).slice();
      } else if (liveHold.length !== columns) {
        liveHold = new Array(columns).fill(0);
      }

      const reducedMotion = frame.flags.reducedMotion === true;
      const amount = stepPresence(playing, dt, reducedMotion);
      idlePhase += IDLE_SPEED_PER_SECOND * (dt / 1000);
      const levels = new Array(columns);
      for (let i = 0; i < columns; i++) {
        const idle = idleWaveValue(idlePhase, i, columns);
        levels[i] = (liveHold[i] ?? 0) * amount + idle * (1 - amount);
      }
      stepPeaks(levels, dt, reducedMotion);
      for (let i = 0; i < columns; i++) {
        stack[i * 2] = litRows(levels[i], rows);
        stack[i * 2 + 1] = litRows(peaks[i], rows) - 1;
      }

      gl.uniform1i(u.uDraw, 1);
      gl.uniform2i(u.uGrid, columns, rows);
      gl.uniform2iv(u.uStack, stack);
      gl.uniform1f(u.uAlpha, 0.45 + 0.55 * amount);
      pass.setStops(u.uPaint, u.uPaintCount, colors.length > 0 ? colors : [FALLBACK]);
      pass.draw();
    },

    dispose() {
      pass.dispose();
    },
  };
}
