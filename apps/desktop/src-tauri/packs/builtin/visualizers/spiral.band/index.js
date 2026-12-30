/**
 * Double Dutch VizRenderer — pack-shipped WebGL module.
 * A plucked rubber band in album colors. The line is a few smooth string
 * modes; bass drives the wide bulges and treble the small ripples. Mode sizes
 * come from the same meter as Bars and ride a springy envelope, so beats
 * snap the band and it wobbles back instead of flickering sample to sample.
 * The band is shaped on the CPU; one full-screen shader draws the backdrop,
 * glow, line and fill from the curve's heights.
 * Contract: export create({ canvas }) → { render(frame), resize, dispose }
 */

const BAR_COUNT = 128;
const GLOW = 0.6;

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
/** Visible range below the running ceiling, as a fraction of the analyser scale. */
const DYNAMIC_WINDOW = 0.36;
/** How fast the auto-gain ceiling relaxes after a loud passage, per second. */
const CEILING_RELEASE_PER_SEC = 0.08;
const LEVEL_WEIGHT = 0.65;
const ONSET_PUNCH = 0.65;
const LEVEL_KNEE = 0.8;
const LEVEL_KNEE_SLOPE = 0.55;
/** Per-band moving average the onset is measured against. */
const ONSET_AVERAGE_MS = 600;
/** Envelope drop speed, in full heights per second. */
const BAR_FALL_PER_SEC = 1.8;

/** String modes on the band: mode 1 is one wide bulge, higher modes ripple. */
const MODES = 6;
/** Mode 1 swing rate. Higher modes swing a little faster (√k), never flicker-fast. */
const MODE_HZ = 0.9;
/** How springy the band is: natural rate of the envelope and how much it overshoots. */
const SPRING_HZ = 2.6;
const SPRING_DAMPING = 0.38;
/** Overall band height at full level, as a fraction of the half-height. */
const BAND_GAIN = 1.25;
/** Playback takes over from the resting wave, then settles back on pause. */
const PRESENCE_IN_MS = 280;
const PRESENCE_OUT_MS = 640;

/** The outline is measured at every point and halfway between. */
const SEGMENTS = (BAR_COUNT - 1) * 2;
/** Canvas 2D: shadowBlur is in backing-store pixels and sigma is half of it. */
const GLOW_SIGMA = (GLOW * 24) / 2;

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
uniform highp sampler2D uCurve;  // height above the middle, CSS px, signed
uniform highp sampler2D uBounds; // per segment: min and max of it within reach
uniform float uLineWidth;
uniform float uSigma;            // glow, CSS px
uniform float uReach;            // CSS px past which line and glow are 0
uniform int uReachSegments;
uniform float uFillAlpha;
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

// The blurred line at distance d from its middle.
float lineGlow(float d, float width) {
  return blurred(d, -width * 0.5, width * 0.5);
}

void main() {
  vec2 px = vec2(gl_FragCoord.x, uPixels.y - gl_FragCoord.y);
  vec2 p = px * (uSize / uPixels);
  float dpr = uPixels.x / uSize.x;
  vec3 color = backdrop(px / uPixels);
  if (uDraw == 0) {
    outColor = vec4(color, 1.0);
    return;
  }

  // The band is mirrored across the middle, so one side is enough.
  float o = abs(p.y - uSize.y * 0.5);
  vec2 q = vec2(p.x, o);
  float segmentWidth = uSize.x / float(${SEGMENTS});
  int seg = clamp(int(p.x / segmentWidth), 0, ${SEGMENTS - 1});
  float height = abs(mix(heightAt(seg), heightAt(seg + 1), p.x / segmentWidth - float(seg)));
  vec3 paint = ramp(uPaint, uPaintCount, p.x / uSize.x);

  // The outline closes with a straight line down each side.
  float leftEnd = abs(heightAt(0));
  float rightEnd = abs(heightAt(${SEGMENTS}));
  float sides = min(
    segmentDistance(q, vec2(0.0), vec2(0.0, leftEnd)),
    segmentDistance(q, vec2(uSize.x, 0.0), vec2(uSize.x, rightEnd))
  );

  vec2 bounds = texelFetch(uBounds, ivec2(seg, 0), 0).xy;
  bool nearCurve = o < bounds.y + uReach && o > bounds.x - uReach;
  if (nearCurve || sides < uReach) {
    // Distance to the band and to its mirror image.
    float near = 1e6;
    float far = 1e6;
    if (nearCurve) {
      int first = max(seg - uReachSegments, 0);
      int last = min(seg + uReachSegments + 1, ${SEGMENTS});
      vec2 a = vec2(float(first) * segmentWidth, heightAt(first));
      for (int i = first; i < last; i++) {
        vec2 b = vec2(float(i + 1) * segmentWidth, heightAt(i + 1));
        near = min(near, segmentDistance(q, a, b));
        far = min(far, segmentDistance(q, a * vec2(1.0, -1.0), b * vec2(1.0, -1.0)));
        a = b;
      }
    }

    // The glow is the outline's shadow: both lines blurred, less the part
    // where they overlap (treated as parallel).
    bool inside = o < height;
    float apart = inside ? near + far : abs(near - far);
    float middle = inside ? abs(near - far) * 0.5 : (near + far) * 0.5;
    float glow = lineGlow(near, uLineWidth) + lineGlow(far, uLineWidth);
    glow -= lineGlow(middle, max(uLineWidth - apart, 0.0));
    // Nothing past the canvas glows back into it, except half of each side.
    glow *= blurred(p.x, 0.0, uSize.x);
    glow += lineGlow(p.x, uLineWidth) * blurred(o, -leftEnd, leftEnd);
    glow += lineGlow(uSize.x - p.x, uLineWidth) * blurred(o, -rightEnd, rightEnd);
    color = mix(color, uPaint[0], clamp(glow, 0.0, 1.0));

    float d = min(min(near, far), sides);
    float line = clamp((uLineWidth * 0.5 - d) * dpr + 0.5, 0.0, 1.0);
    color = mix(color, paint, line);
  }

  float fill = clamp((height - o) * dpr + 0.5, 0.0, 1.0);
  color = mix(color, paint, fill * uFillAlpha);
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
 * end doesn't duplicate the same coarse bass bin.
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
  /** False until this band count has seen a frame, so the first one is not a hit. */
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

/** Damped springs that chase the meter, giving each mode a rubbery snap. */
function createSprings(count) {
  const value = new Array(count).fill(0);
  const velocity = new Array(count).fill(0);
  const omega = 2 * Math.PI * SPRING_HZ;
  const stiffness = omega * omega;
  const damping = 2 * SPRING_DAMPING * omega;

  return function step(targets, dt) {
    const seconds = dt / 1000;
    for (let i = 0; i < count; i++) {
      const pull = stiffness * ((targets[i] ?? 0) - value[i]);
      velocity[i] += (pull - damping * velocity[i]) * seconds;
      value[i] += velocity[i] * seconds;
    }
    return value;
  };
}

/** Sample the band: standing string modes pinned at both ends. */
function bandShape(amplitudes, phases, sampleCount) {
  const samples = new Array(sampleCount);
  const span = Math.max(sampleCount - 1, 1);
  for (let i = 0; i < sampleCount; i++) {
    const x = i / span;
    let y = 0;
    for (let k = 0; k < amplitudes.length; k++) {
      const mode = k + 1;
      const weight = 1 / (1 + 0.45 * k);
      y +=
        Math.max(0, amplitudes[k]) *
        weight *
        Math.sin(mode * Math.PI * x) *
        Math.cos(phases[k]);
    }
    samples[i] = Math.tanh(y * BAND_GAIN);
  }
  return samples;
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

/**
 * Per segment, the lowest and highest the band gets within `reach` segments,
 * measured from the middle on either side.
 */
function curveBounds(heights, reach, out) {
  for (let s = 0; s < SEGMENTS; s++) {
    let min = Infinity, max = -Infinity;
    const last = Math.min(SEGMENTS, s + reach + 1);
    for (let i = Math.max(0, s - reach); i <= last; i++) {
      const h = Math.abs(heights[i]);
      if (h < min) min = h;
      if (h > max) max = h;
      if (i < last && heights[i] * heights[i + 1] < 0) min = 0;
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
      throw new Error("double dutch shader: " + gl.getShaderInfoLog(shader));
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
    throw new Error("double dutch program: " + gl.getProgramInfoLog(program));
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
  if (!gl) throw new Error("double dutch needs WebGL 2");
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
  /** Last plucked shape, held while playback settles into the resting wave. */
  let liveHold = new Array(BAR_COUNT).fill(0);
  let liveEnergy = 0;
  const measure = createMeter();
  const springs = createSprings(MODES);
  const phases = Array.from({ length: MODES }, (_, k) => k * 1.7);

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
      const dt = Math.min(64, frame.time?.deltaMs ?? 16);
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
        const amplitudes = springs(
          measure(frame.audio.frequencies, MODES, dt),
          dt,
        );
        const seconds = dt / 1000;
        for (let k = 0; k < MODES; k++) {
          phases[k] += 2 * Math.PI * MODE_HZ * Math.sqrt(k + 1) * seconds;
        }
        liveHold = bandShape(amplitudes, phases, BAR_COUNT);
        let sum = 0;
        for (const a of amplitudes) sum += Math.max(0, a);
        liveEnergy = sum / MODES;
      }

      const amount = stepPresence(
        playing,
        dt,
        frame.flags.reducedMotion === true,
      );
      idlePhase += IDLE_SPEED_PER_SECOND * (dt / 1000);
      const samples = new Array(BAR_COUNT);
      for (let i = 0; i < BAR_COUNT; i++) {
        const idle =
          (idleWaveValue(idlePhase, i, BAR_COUNT) - IDLE_WAVE_BASE) * 2;
        samples[i] = liveHold[i] * amount + idle * (1 - amount);
      }

      const lineWidth = Math.max(1.5, height * 0.02);
      const dpr = canvas.width / Math.max(width, 1);
      const sigma = Math.max(GLOW_SIGMA / dpr, 0.01);
      const reach = lineWidth / 2 + 3 * sigma + 1;
      const reachSegments = Math.ceil(reach / (width / SEGMENTS));
      outlineCurve(samples, height * 0.42, curveData);
      curveBounds(curveData, reachSegments, boundsData);
      curve.upload(curveData);
      bounds.upload(boundsData);

      gl.uniform1i(u.uDraw, 1);
      gl.uniform1f(u.uLineWidth, lineWidth);
      gl.uniform1f(u.uSigma, sigma);
      gl.uniform1f(u.uReach, reach);
      gl.uniform1i(u.uReachSegments, reachSegments);
      gl.uniform1f(u.uFillAlpha, 0.18 + liveEnergy * amount * 0.35);
      pass.setStops(u.uPaint, u.uPaintCount, colors.length > 0 ? colors : [FALLBACK]);
      pass.draw();
    },

    dispose() {
      curve.dispose();
      bounds.dispose();
      pass.dispose();
    },
  };
}
