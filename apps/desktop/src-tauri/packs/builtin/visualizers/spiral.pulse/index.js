/**
 * Pulse — pack-shipped WebGL module.
 * A mirrored waveform. Each column is the peak of its slice, so transients
 * stay spikes. The slopes between them are blurred, and only peaks that
 * stand clear of their neighbors keep their height, so the line stays
 * spiky without the jagged oscilloscope corners.
 * The waveform is shaped on the CPU; the GPU draws the backdrop, fill, glow
 * and line in one full-screen pass from the curve's points. (WebKit draws 2D
 * canvas on the CPU, which cost Pulse about twice the energy on iOS.)
 * Contract: export create({ canvas }) → { render(frame), resize, dispose }
 */

const COLUMN_COUNT = 128;
const MIRROR = true;
const GLOW = 0.6;
const ORIENTATION = "horizontal";

// Phase per second (0.00032 per frame at 60 fps). Time-based so the idle wave
// keeps its speed when the frame rate varies with viewport size.
const IDLE_SPEED_PER_SECOND = 0.0192;
const IDLE_WAVE_FREQ = 180;
const IDLE_WAVE_SPREAD = 0.22;
const IDLE_WAVE_AMP = 0.22;
const IDLE_WAVE_BASE = 0.1;

/** Neighbor span of the blur that rounds the slopes between spikes. */
const SMOOTH_RADIUS = 3;
/** How much of a distinct peak's height survives the blur. */
const PEAK_KEEP = 0.9;
/** A bump has to stand this far above its neighbors before it stays a spike. */
const PEAK_PROMINENCE = 0.05;
/** Cardinal-spline tension. Lower is rounder; higher stays closer to the samples. */
const CURVE_TENSION = 0.5;
/** Outer fraction of the wave that settles into the center line. */
const EDGE_TAPER = 0.05;
/** Spike rise and settle. Short on purpose: each frame is a new slice of audio. */
const ATTACK_MS = 22;
const RELEASE_MS = 68;

function idleWaveValue(phase, index, count) {
  const spread = (index / Math.max(count - 1, 1)) * IDLE_WAVE_SPREAD * count;
  return (
    (Math.sin(phase * IDLE_WAVE_FREQ + spread) + 1) * 0.5 * IDLE_WAVE_AMP +
    IDLE_WAVE_BASE
  );
}

/** Loudest sample in each column. Spikes survive; zero-crossing chatter does not. */
function peakEnvelope(source, sampleCount) {
  const peaks = new Array(sampleCount);
  const n = source.length;
  for (let i = 0; i < sampleCount; i++) {
    const start = Math.floor((i * n) / sampleCount);
    const end = Math.max(start + 1, Math.floor(((i + 1) * n) / sampleCount));
    let peak = 0;
    const last = Math.min(end, n);
    for (let j = start; j < last; j++) {
      const value = Math.abs(source[j] ?? 0);
      if (value > peak) peak = value;
    }
    peaks[i] = peak;
  }
  return peaks;
}

function blurEnvelope(values, radius) {
  const n = values.length;
  const out = new Array(n);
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
 * Blur the body, then lift local peaks back up so the tips stay spiky
 * while the slopes between them stay smooth.
 */
function softenEnvelope(values) {
  const soft = blurEnvelope(values, SMOOTH_RADIUS);
  const out = new Array(values.length);
  for (let i = 0; i < values.length; i++) {
    const peak = values[i] ?? 0;
    const prev = values[Math.max(0, i - 1)] ?? peak;
    const next = values[Math.min(values.length - 1, i + 1)] ?? peak;
    const prominence = peak - Math.max(prev, next);
    if (prominence >= PEAK_PROMINENCE) {
      const keep = Math.min(1, PEAK_KEEP + prominence);
      out[i] = peak * keep + soft[i] * (1 - keep);
    } else {
      out[i] = soft[i];
    }
  }
  return out;
}

function taperEdges(values) {
  const n = values.length;
  const edge = Math.max(1, Math.round((n - 1) * EDGE_TAPER));
  for (let i = 0; i < edge; i++) {
    const gain = i / edge;
    values[i] *= gain;
    values[n - 1 - i] *= gain;
  }
  return values;
}

function shapeWaveform(source, sampleCount) {
  return taperEdges(softenEnvelope(peakEnvelope(source, sampleCount)));
}

/** Smooth curve through every point, so peaks keep their height. */

function followTargets(display, targets, dt) {
  if (display.length !== targets.length) {
    return targets.slice();
  }
  const attack = 1 - Math.exp(-dt / ATTACK_MS);
  const release = 1 - Math.exp(-dt / RELEASE_MS);
  for (let i = 0; i < targets.length; i++) {
    const target = targets[i] ?? 0;
    const blend = target >= display[i] ? attack : release;
    display[i] += (target - display[i]) * blend;
  }
  return display;
}


/** Points per spline segment the shader measures the line against. */
const SUBDIV = 4;
const SEGMENTS = COLUMN_COUNT - 1;
const POINTS = SEGMENTS * SUBDIV + 1;
const MAX_STOPS = 8;
/** Pulse's line width, as a fraction of the height. */
const LINE_WIDTH = 0.018;
/** Canvas 2D: shadowBlur is in backing-store pixels and sigma is half of it. */
const SHADOW_BLUR = GLOW * 24;
const FALLBACK = [0x88 / 255, 0x88 / 255, 0x88 / 255];

const VERTEX = `#version 300 es
in vec2 aPos;
void main() { gl_Position = vec4(aPos, 0.0, 1.0); }
`;

const FRAGMENT = `#version 300 es
precision highp float;
precision highp int;
uniform highp sampler2D uPoints; // x, height above the middle (CSS px)
uniform highp sampler2D uBounds; // per segment: min and max height within reach
uniform vec2 uSize;              // CSS px
uniform vec2 uPixels;            // backing-store px
uniform float uDpr;
uniform float uLineWidth;
uniform float uSigma;            // glow, CSS px
uniform float uReach;            // CSS px past which line and glow are 0
uniform int uReachSegments;
uniform float uSegmentWidth;
uniform int uWave;               // 0: backdrop only
uniform float uFillAlpha;
uniform vec3 uLine[${MAX_STOPS}];
uniform int uLineCount;
uniform vec3 uWash[${MAX_STOPS}];
uniform int uWashCount;
uniform vec3 uGlowColor;
out vec4 outColor;

vec3 ramp(vec3 stops[${MAX_STOPS}], int count, float t) {
  if (count <= 1) return stops[0];
  float f = clamp(t, 0.0, 1.0) * float(count - 1);
  int i = min(int(floor(f)), count - 2);
  return mix(stops[i], stops[i + 1], f - float(i));
}

float erfApprox(float x) {
  // Abramowitz and Stegun 7.1.26.
  float s = sign(x);
  x = abs(x);
  float t = 1.0 / (1.0 + 0.3275911 * x);
  float y = 1.0 - (((((1.061405429 * t - 1.453152027) * t) + 1.421413741) * t - 0.284496736) * t + 0.254829592) * t * exp(-x * x);
  return s * y;
}

float segmentDistance(vec2 p, vec2 a, vec2 b) {
  vec2 ab = b - a;
  float h = clamp(dot(p - a, ab) / max(dot(ab, ab), 1e-6), 0.0, 1.0);
  return length(p - a - ab * h);
}

void main() {
  vec2 px = vec2(gl_FragCoord.x, uPixels.y - gl_FragCoord.y);
  vec2 p = px * (uSize / uPixels);
  float t = p.x / uSize.x;
  float mid = uSize.y * 0.5;
  float aa = 0.5 / uDpr;

  // Backdrop: black, a faint wash of the palette, deepest at the bottom.
  vec3 color = vec3(0.0);
  if (uWashCount > 0) {
    color = ramp(uWash, uWashCount, t) * 0.26;
    color *= 1.0 - 0.6 * (1.0 - p.y / uSize.y);
  }
  if (uWave == 0) {
    outColor = vec4(color, 1.0);
    return;
  }

  vec3 paint = ramp(uLine, uLineCount, t);
  float o = abs(p.y - mid);
  int seg = clamp(int(p.x / uSegmentWidth), 0, ${SEGMENTS - 1});

  // The wave's height here, for the fill.
  float height = 0.0;
  for (int k = 0; k < ${SUBDIV}; k++) {
    vec2 a = texelFetch(uPoints, ivec2(seg * ${SUBDIV} + k, 0), 0).xy;
    vec2 b = texelFetch(uPoints, ivec2(seg * ${SUBDIV} + k + 1, 0), 0).xy;
    if (p.x >= a.x && p.x <= b.x) {
      height = mix(a.y, b.y, (p.x - a.x) / max(b.x - a.x, 1e-6));
    }
  }
  float fill = clamp((height - o) / (2.0 * aa) + 0.5, 0.0, 1.0);
  color = mix(color, paint, fill * uFillAlpha);

  vec2 bounds = texelFetch(uBounds, ivec2(seg, 0), 0).xy;
  if (o > bounds.y + uReach || o < bounds.x - uReach) {
    outColor = vec4(color, 1.0);
    return;
  }

  // Distance to the line: one side is enough, the wave is mirrored.
  vec2 q = vec2(p.x, o);
  float d = 1e6;
  int first = max(seg - uReachSegments, 0) * ${SUBDIV};
  int last = min(seg + uReachSegments + 1, ${SEGMENTS}) * ${SUBDIV};
  vec2 a = texelFetch(uPoints, ivec2(first, 0), 0).xy;
  for (int i = first; i < last; i++) {
    vec2 b = texelFetch(uPoints, ivec2(i + 1, 0), 0).xy;
    d = min(d, segmentDistance(q, a, b));
    a = b;
  }

  // The glow: the line's shadow, a Gaussian blur of it in the first colour.
  float half_ = uLineWidth * 0.5;
  float k = 1.0 / (uSigma * 1.41421356);
  float glow = 0.5 * (erfApprox((d + half_) * k) - erfApprox((d - half_) * k));
  color = mix(color, uGlowColor, clamp(glow, 0.0, 1.0));
  float line = clamp((half_ - d) / (2.0 * aa) + 0.5, 0.0, 1.0);
  color = mix(color, paint, line);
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

function compile(gl, type, source) {
  const shader = gl.createShader(type);
  gl.shaderSource(shader, source);
  gl.compileShader(shader);
  if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS) && !gl.isContextLost()) {
    throw new Error("pulse shader: " + gl.getShaderInfoLog(shader));
  }
  return shader;
}

function floatTexture(gl, width) {
  const texture = gl.createTexture();
  gl.bindTexture(gl.TEXTURE_2D, texture);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  gl.texImage2D(gl.TEXTURE_2D, 0, gl.RG32F, width, 1, 0, gl.RG, gl.FLOAT, null);
  return texture;
}

/**
 * The curve Pulse strokes (a cardinal spline through the columns), sampled
 * SUBDIV times per segment, as x and distance from the middle.
 */
function splinePoints(samples, width, amplitude, out) {
  const n = samples.length;
  const span = Math.max(n - 1, 1);
  const scale = (1 - CURVE_TENSION) / 2;
  const x = (i) => (Math.min(n - 1, Math.max(0, i)) / span) * width;
  const y = (i) => (samples[Math.min(n - 1, Math.max(0, i))] ?? 0) * amplitude;
  let o = 0;
  for (let i = 0; i < n - 1; i++) {
    const x1 = x(i), y1 = y(i), x2 = x(i + 1), y2 = y(i + 1);
    const c1x = x1 + (x2 - x(i - 1)) * scale, c1y = y1 + (y2 - y(i - 1)) * scale;
    const c2x = x2 - (x(i + 2) - x1) * scale, c2y = y2 - (y(i + 2) - y1) * scale;
    for (let k = 0; k < SUBDIV; k++) {
      const t = k / SUBDIV, u = 1 - t;
      const a = u * u * u, b = 3 * u * u * t, c = 3 * u * t * t, d = t * t * t;
      out[o++] = a * x1 + b * c1x + c * c2x + d * x2;
      // Folded: where the wave dips below the middle it crosses its mirror,
      // and 2D fills those loops (nonzero winding).
      out[o++] = Math.abs(a * y1 + b * c1y + c * c2y + d * y2);
    }
  }
  out[o++] = x(n - 1);
  out[o++] = Math.abs(y(n - 1));
}

/** Per segment, the lowest and highest point within `reach` segments. */
function segmentBounds(points, reach, out) {
  const lo = new Float32Array(SEGMENTS);
  const hi = new Float32Array(SEGMENTS);
  for (let s = 0; s < SEGMENTS; s++) {
    let min = Infinity, max = -Infinity;
    for (let k = 0; k <= SUBDIV; k++) {
      const h = points[(s * SUBDIV + k) * 2 + 1];
      if (h < min) min = h;
      if (h > max) max = h;
    }
    lo[s] = min;
    hi[s] = max;
  }
  for (let s = 0; s < SEGMENTS; s++) {
    let min = Infinity, max = -Infinity;
    for (let j = Math.max(0, s - reach); j <= Math.min(SEGMENTS - 1, s + reach); j++) {
      if (lo[j] < min) min = lo[j];
      if (hi[j] > max) max = hi[j];
    }
    out[s * 2] = min;
    out[s * 2 + 1] = max;
  }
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
  if (!gl) throw new Error("pulse needs WebGL 2");

  const program = gl.createProgram();
  const vs = compile(gl, gl.VERTEX_SHADER, VERTEX);
  const fs = compile(gl, gl.FRAGMENT_SHADER, FRAGMENT);
  gl.attachShader(program, vs);
  gl.attachShader(program, fs);
  gl.linkProgram(program);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS) && !gl.isContextLost()) {
    throw new Error("pulse program: " + gl.getProgramInfoLog(program));
  }
  gl.useProgram(program);
  const u = {};
  for (const name of [
    "uPoints", "uBounds", "uSize", "uPixels", "uDpr", "uLineWidth", "uSigma",
    "uReach", "uReachSegments", "uSegmentWidth", "uWave", "uFillAlpha",
    "uLine", "uLineCount", "uWash", "uWashCount", "uGlowColor",
  ]) {
    u[name] = gl.getUniformLocation(program, name);
  }

  // One triangle that covers the screen.
  const buffer = gl.createBuffer();
  gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);
  const vao = gl.createVertexArray();
  gl.bindVertexArray(vao);
  const aPos = gl.getAttribLocation(program, "aPos");
  gl.enableVertexAttribArray(aPos);
  gl.vertexAttribPointer(aPos, 2, gl.FLOAT, false, 0, 0);

  const pointsTexture = floatTexture(gl, POINTS);
  const boundsTexture = floatTexture(gl, SEGMENTS);
  gl.uniform1i(u.uPoints, 0);
  gl.uniform1i(u.uBounds, 1);
  const points = new Float32Array(POINTS * 2);
  const bounds = new Float32Array(SEGMENTS * 2);
  const lineStops = new Float32Array(MAX_STOPS * 3);
  const washStops = new Float32Array(MAX_STOPS * 3);

  let idlePhase = 0;
  let display = [];

  return {
    // The runtime sizes the canvas; each frame reads it.
    resize() {},

    render(frame) {
      if (gl.isContextLost()) return;
      const { width, height } = frame.size;
      const dt = Math.min(64, frame.time?.deltaMs ?? 16);
      const colors = stopsOf(frame.trackMetadata.artColors);
      const accent = stopsOf([frame.theme?.tokens?.["color-accent"]]);
      const wash = colors.length > 0 ? colors : accent;
      const line = colors.length > 0 ? colors : [FALLBACK];

      let targets = null;
      if (frame.audio.isPlaying && frame.audio.waveform.length > 0) {
        targets = shapeWaveform(frame.audio.waveform, COLUMN_COUNT);
      }
      let wave = 1;
      if (!targets) {
        if (frame.audio.isPlaying) {
          wave = 0;
        } else {
          targets = new Array(COLUMN_COUNT);
          idlePhase += IDLE_SPEED_PER_SECOND * (dt / 1000);
          for (let i = 0; i < COLUMN_COUNT; i++) {
            targets[i] = (idleWaveValue(idlePhase, i, COLUMN_COUNT) - IDLE_WAVE_BASE) * 2;
          }
          taperEdges(targets);
        }
      }

      gl.viewport(0, 0, canvas.width, canvas.height);
      gl.useProgram(program);
      gl.bindVertexArray(vao);
      gl.uniform2f(u.uSize, width, height);
      gl.uniform2f(u.uPixels, canvas.width, canvas.height);
      gl.uniform1f(u.uDpr, canvas.width / Math.max(width, 1));
      wash.forEach((c, i) => washStops.set(c, i * 3));
      gl.uniform3fv(u.uWash, washStops);
      gl.uniform1i(u.uWashCount, wash.length);
      gl.uniform1i(u.uWave, wave);

      if (wave) {
        display = followTargets(display, targets, dt);
        const lineWidth = Math.max(1.5, height * LINE_WIDTH);
        const sigma = Math.max(SHADOW_BLUR / 2 / (canvas.width / Math.max(width, 1)), 0.01);
        const reach = lineWidth / 2 + 3 * sigma + 1;
        const segmentWidth = width / SEGMENTS;
        const reachSegments = Math.ceil(reach / segmentWidth);
        splinePoints(display, width, height * 0.42, points);
        segmentBounds(points, reachSegments, bounds);
        gl.activeTexture(gl.TEXTURE0);
        gl.bindTexture(gl.TEXTURE_2D, pointsTexture);
        gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, 0, POINTS, 1, gl.RG, gl.FLOAT, points);
        gl.activeTexture(gl.TEXTURE1);
        gl.bindTexture(gl.TEXTURE_2D, boundsTexture);
        gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, 0, SEGMENTS, 1, gl.RG, gl.FLOAT, bounds);
        line.forEach((c, i) => lineStops.set(c, i * 3));
        gl.uniform3fv(u.uLine, lineStops);
        gl.uniform1i(u.uLineCount, line.length);
        gl.uniform3fv(u.uGlowColor, line[0]);
        gl.uniform1f(u.uLineWidth, lineWidth);
        gl.uniform1f(u.uSigma, sigma);
        gl.uniform1f(u.uReach, reach);
        gl.uniform1i(u.uReachSegments, reachSegments);
        gl.uniform1f(u.uSegmentWidth, segmentWidth);
        gl.uniform1f(u.uFillAlpha, 0.2 + frame.audio.overallEnergy * 0.34);
      }
      gl.drawArrays(gl.TRIANGLES, 0, 3);
    },

    dispose() {
      gl.deleteTexture(pointsTexture);
      gl.deleteTexture(boundsTexture);
      gl.deleteBuffer(buffer);
      gl.deleteVertexArray(vao);
      gl.deleteProgram(program);
      gl.deleteShader(vs);
      gl.deleteShader(fs);
    },
  };
}
