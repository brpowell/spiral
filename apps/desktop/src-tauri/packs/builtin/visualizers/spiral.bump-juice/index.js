/**
 * Bump Juice VizRenderer — pack-shipped WebGL module.
 * Filled album-palette spectrum. Levels come from the same meter as Bars:
 * musical bands, a running loudness ceiling, and a beat onset. The outline is
 * shaped on the CPU; one full-screen shader draws the backdrop, glow, liquid
 * and edge line from the curve's heights.
 * Contract: export create({ canvas }) → { render(frame), resize, dispose }
 */

const BAR_COUNT = 96;
const GLOW = 0.7;

const IDLE_WAVE_AMP = 0.34;
const IDLE_WAVE_BASE = 0.07;

/** Host analyser bytes span this many dB (minDecibels −100 → maxDecibels −30). */
const ANALYSER_DB_RANGE = 70;
/** Bands stop around 14 kHz; above that most masters are empty air. */
const MUSICAL_BIN_RATIO = 0.62;
/** Where the outline starts, in bins. Below one so the kick gets its own room. */
const FIRST_BIN = 0.75;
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
 * for the beat, so a hit rises without the outline pinning at full.
 */
const LEVEL_WEIGHT = 0.8;
const ONSET_PUNCH = 0.65;
/** Above this height, extra loudness is compressed so the outline doesn't pin. */
const LEVEL_KNEE = 0.8;
const LEVEL_KNEE_SLOPE = 0.55;
/** Per-band moving average the onset is measured against. */
const ONSET_AVERAGE_MS = 600;
/** Outline drop speed, in full heights per second. */
const BAR_FALL_PER_SEC = 1.2;
/** Playback takes over from the resting wave, then settles back on pause. */
const PRESENCE_IN_MS = 280;
const PRESENCE_OUT_MS = 640;
/** How many neighboring bands blend into each point of the outline. */
const OUTLINE_RADIUS = 3;

/** The outline is measured at every point and halfway between. */
const SEGMENTS = (BAR_COUNT - 1) * 2;
/** Canvas 2D: shadowBlur is in backing-store pixels and sigma is half of it. */
const GLOW_SIGMA = (GLOW * 24) / 2;
/** The edge line, in CSS pixels. */
const LINE_WIDTH = 1;
const LINE_ALPHA = 0.7;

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
uniform vec3 uPaint[${MAX_STOPS}]; // left, middle and right of the liquid
uniform vec3 uGlowColor;
uniform vec3 uLineColor;
uniform highp sampler2D uCurve;  // height above the bottom, CSS px
uniform highp sampler2D uBounds; // per segment: min and max of it within reach
uniform float uLineWidth;
uniform float uSigma;            // glow, CSS px
uniform float uReach;            // CSS px past which line and glow are 0
uniform int uReachSegments;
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

float erfApprox(float x) {
  // Abramowitz and Stegun 7.1.26.
  float s = sign(x);
  x = abs(x);
  float t = 1.0 / (1.0 + 0.3275911 * x);
  float y = 1.0 - (((((1.061405429 * t - 1.453152027) * t) + 1.421413741) * t - 0.284496736) * t + 0.254829592) * t * exp(-x * x);
  return s * y;
}

// How much of a Gaussian blur centred on x falls between a and b.
float blurred(float x, float a, float b) {
  float k = 1.0 / (uSigma * 1.41421356);
  return 0.5 * (erfApprox((x - a) * k) - erfApprox((x - b) * k));
}

float segmentDistance(vec2 p, vec2 a, vec2 b) {
  vec2 ab = b - a;
  float h = clamp(dot(p - a, ab) / max(dot(ab, ab), 1e-6), 0.0, 1.0);
  return length(p - a - ab * h);
}

float heightAt(int i) {
  return texelFetch(uCurve, ivec2(i, 0), 0).x;
}

void main() {
  vec2 px = vec2(gl_FragCoord.x, uPixels.y - gl_FragCoord.y);
  float dpr = uPixels.x / uSize.x;
  vec3 color = backdrop(px / uPixels);
  if (uDraw == 0) {
    outColor = vec4(color, 1.0);
    return;
  }

  // Up from the bottom left, in CSS px.
  vec2 p = vec2(px.x, uPixels.y - px.y) * (uSize / uPixels);
  float segmentWidth = uSize.x / float(${SEGMENTS});
  int seg = clamp(int(p.x / segmentWidth), 0, ${SEGMENTS - 1});
  float height = mix(heightAt(seg), heightAt(seg + 1), p.x / segmentWidth - float(seg));

  vec2 bounds = texelFetch(uBounds, ivec2(seg, 0), 0).xy;
  if (p.y > bounds.y + uReach) {
    outColor = vec4(color, 1.0);
    return;
  }
  // Distance to the surface. Far below it, the glow and liquid are full.
  float d = uReach;
  if (p.y > bounds.x - uReach) {
    int first = max(seg - uReachSegments, 0);
    int last = min(seg + uReachSegments + 1, ${SEGMENTS});
    vec2 a = vec2(float(first) * segmentWidth, heightAt(first));
    for (int i = first; i < last; i++) {
      vec2 b = vec2(float(i + 1) * segmentWidth, heightAt(i + 1));
      d = min(d, segmentDistance(p, a, b));
      a = b;
    }
  }
  float depth = p.y < height ? d : -d;

  // The glow is the liquid's shadow: a blur of its shape, which stops at the
  // sides and bottom of the canvas.
  float glow = blurred(depth, 0.0, 1e4) * blurred(p.x, 0.0, uSize.x) * blurred(p.y, 0.0, 1e4);
  color = mix(color, uGlowColor, glow * uAlpha);

  float liquid = clamp(depth * dpr + 0.5, 0.0, 1.0);
  color = mix(color, ramp(uPaint, 3, p.x / uSize.x), liquid * uAlpha);

  // The line runs around the whole shape; half of it shows along the canvas.
  float edge = d;
  if (p.y < height) edge = min(edge, min(p.y, min(p.x, uSize.x - p.x)));
  float line = clamp((uLineWidth * 0.5 - edge) * dpr + 0.5, 0.0, 1.0);
  color = mix(color, uLineColor, line * float(${LINE_ALPHA}));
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

/** The palette as a ramp, read at `t` from 0 to 1. */
function colorAt(stops, t) {
  const at = Math.min(1, Math.max(0, t)) * (stops.length - 1);
  const i = Math.floor(at);
  const from = stops[i];
  const to = stops[Math.min(i + 1, stops.length - 1)];
  return from.map((c, k) => c + (to[k] - c) * (at - i));
}

/** A few swells drifting across the surface, so the resting juice keeps reshaping. */
function idleWaveValue(time, index, count) {
  const x = index / Math.max(count - 1, 1);
  const swell = Math.sin(x * Math.PI * 2 * 1.15 - time * 1.35);
  const chop = Math.sin(x * Math.PI * 2 * 2.65 + time * 2.05);
  const ripple = Math.sin(x * Math.PI * 2 * 4.6 - time * 2.7);
  const mixed = swell * 0.55 + chop * 0.3 + ripple * 0.15;
  const breath = 0.8 + 0.2 * Math.sin(time * 0.42);
  return IDLE_WAVE_BASE + ((mixed + 1) * 0.5) * IDLE_WAVE_AMP * breath;
}

/**
 * Log-spaced band edges, in fractional bins. There are about as many points
 * as bins, so whole-bin edges would collapse to a linear scale and hand most
 * of the width to quiet treble.
 */
function bandEdges(binCount, columns) {
  const maxBin = (binCount - 1) * MUSICAL_BIN_RATIO;
  const edges = [];
  for (let i = 0; i <= columns; i++) {
    edges.push(FIRST_BIN * Math.pow(maxBin / FIRST_BIN, i / columns));
  }
  return edges;
}

/** Interpolates bands narrower than a bin; wider ones take their loudest bin. */
function sampleBand(data, lo, hi) {
  const last = data.length - 1;
  if (hi - lo < 1) {
    const center = Math.min(last, (lo + hi) / 2);
    const below = Math.floor(center);
    const a = data[below] ?? 0;
    const b = data[Math.min(last, below + 1)] ?? 0;
    return a + (b - a) * (center - below);
  }
  let peak = 0;
  for (let b = Math.ceil(lo); b <= Math.min(last, Math.floor(hi)); b++) {
    const value = data[b] ?? 0;
    if (value > peak) peak = value;
  }
  return peak;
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
  /** False until this point count has seen a frame, so the first one is not a hit. */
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
      const peak = sampleBand(data, edges[i], edges[i + 1]);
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

function smoothOutline(values) {
  const n = values.length;
  const out = new Array(n);
  const radius = OUTLINE_RADIUS;
  for (let i = 0; i < n; i++) {
    let acc = 0;
    let weight = 0;
    for (let k = -radius; k <= radius; k++) {
      const j = Math.min(n - 1, Math.max(0, i + k));
      const w = radius + 1 - Math.abs(k);
      acc += (values[j] ?? 0) * w;
      weight += w;
    }
    out[i] = weight > 0 ? acc / weight : 0;
  }
  return out;
}

/**
 * The rounded outline through `values`, at every point and halfway between:
 * quadratics from midpoint to midpoint with the points as controls. The first
 * one starts on the first point and the last half step is straight.
 */
function outlineCurve(values, scale, out) {
  const n = values.length;
  const v = (i) => (values[i] ?? 0) * scale;
  const mid = (i) => (v(i) + v(i + 1)) / 2;
  for (let i = 0; i < n - 1; i++) {
    out[i * 2] = i === 0 ? v(0) : (mid(i - 1) + 2 * v(i) + mid(i)) / 4;
    out[i * 2 + 1] = mid(i);
  }
  out[(n - 1) * 2] = v(n - 1);
  // The first quadratic spans one and a half steps, so x isn't linear in t.
  for (const x of [0.5, 1]) {
    const t = 2 - Math.sqrt(4 - 2 * x);
    out[x * 2] = (1 - t) * (1 - t) * v(0) + 2 * t * (1 - t) * v(1) + t * t * mid(1);
  }
}

/** Per segment, the lowest and highest the surface gets within `reach` segments. */
function curveBounds(heights, reach, out) {
  for (let s = 0; s < SEGMENTS; s++) {
    let min = Infinity, max = -Infinity;
    const last = Math.min(SEGMENTS, s + reach + 1);
    for (let i = Math.max(0, s - reach); i <= last; i++) {
      const h = heights[i];
      if (h < min) min = h;
      if (h > max) max = h;
    }
    out[s * 2] = min;
    out[s * 2 + 1] = max;
  }
}

/** A one-row float texture the shader reads with texelFetch. */
function dataTexture(gl, unit, width, internalFormat, format) {
  const texture = gl.createTexture();
  const bind = () => {
    gl.activeTexture(gl.TEXTURE0 + unit);
    gl.bindTexture(gl.TEXTURE_2D, texture);
  };
  bind();
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  gl.texImage2D(gl.TEXTURE_2D, 0, internalFormat, width, 1, 0, format, gl.FLOAT, null);
  return {
    upload(data) {
      bind();
      gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, 0, width, 1, format, gl.FLOAT, data);
    },
    dispose() {
      gl.deleteTexture(texture);
    },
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
      throw new Error("bump juice shader: " + gl.getShaderInfoLog(shader));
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
    throw new Error("bump juice program: " + gl.getProgramInfoLog(program));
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
  if (!gl) throw new Error("bump juice needs WebGL 2");
  const pass = createPass(gl, FRAGMENT);
  const { u } = pass;
  const curve = dataTexture(gl, 0, SEGMENTS + 1, gl.R32F, gl.RED);
  const bounds = dataTexture(gl, 1, SEGMENTS, gl.RG32F, gl.RG);
  gl.uniform1i(u.uCurve, 0);
  gl.uniform1i(u.uBounds, 1);
  const curveData = new Float32Array(SEGMENTS + 1);
  const boundsData = new Float32Array(SEGMENTS * 2);

  let idlePhase = 0;
  /** -1 until the first frame, so a still snapshot starts in the right pose. */
  let presence = -1;
  /** Last live outline, held while playback settles into the resting wave. */
  let liveHold = new Array(BAR_COUNT).fill(0);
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
      const magnitudes = new Array(BAR_COUNT);
      for (let i = 0; i < BAR_COUNT; i++) {
        const idle = idleWaveValue(idlePhase, i, BAR_COUNT);
        magnitudes[i] = liveHold[i] * amount + idle * (1 - amount);
      }

      const lineWidth = LINE_WIDTH;
      const dpr = canvas.width / Math.max(width, 1);
      const sigma = Math.max(GLOW_SIGMA / dpr, 0.01);
      const reach = lineWidth / 2 + 3 * sigma + 1;
      const reachSegments = Math.ceil(reach / (width / SEGMENTS));
      outlineCurve(smoothOutline(magnitudes), height * 0.92, curveData);
      curveBounds(curveData, reachSegments, boundsData);
      curve.upload(curveData);
      bounds.upload(boundsData);

      const palette = colors.length > 0 ? colors : [FALLBACK];
      gl.uniform1i(u.uDraw, 1);
      gl.uniform1f(u.uLineWidth, lineWidth);
      gl.uniform1f(u.uSigma, sigma);
      gl.uniform1f(u.uReach, reach);
      gl.uniform1i(u.uReachSegments, reachSegments);
      gl.uniform1f(u.uAlpha, 0.55 + frame.audio.overallEnergy * amount * 0.35);
      gl.uniform3fv(u.uPaint, [0, 0.5, 1].flatMap((t) => colorAt(palette, t)));
      gl.uniform3fv(u.uGlowColor, palette[0]);
      gl.uniform3fv(u.uLineColor, colorAt(palette, 0.7));
      pass.draw();
    },

    dispose() {
      curve.dispose();
      bounds.dispose();
      pass.dispose();
    },
  };
}
