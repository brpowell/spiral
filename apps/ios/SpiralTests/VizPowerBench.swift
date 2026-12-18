import WebKit
import XCTest

/// Not a regular test: runs Pulse's real draw code in the ways the runtime
/// could draw it, for profiling on a device. Skipped unless SPIRAL_VIZ_BENCH=1
/// (pass TEST_RUNNER_SPIRAL_VIZ_BENCH=1 to xcodebuild).
///
/// - SPIRAL_VIZ_BENCH_PACED="where,dpr,glow|noglow,fps,grad|solid|layer;..."
///   runs each configuration at display rate for SPIRAL_VIZ_BENCH_SECONDS
///   (default 30) and prints its start and end, to cut a trace recorded with
///   `xctrace record --all-processes` by phase. `where` is worker (the
///   runtime's transferToImageBitmap path), placeholder (a canvas transferred
///   with transferControlToOffscreen), main or none (an idle page).
/// - SPIRAL_VIZ_BENCH_SNAPSHOTS=<folder> writes one frame of each stroke.
/// - Otherwise it times 240 frames of each configuration back to back.
@MainActor
final class VizPowerBench: XCTestCase {
    func testPulseDrawCost() async throws {
        try XCTSkipUnless(ProcessInfo.processInfo.environment["SPIRAL_VIZ_BENCH"] == "1", "set SPIRAL_VIZ_BENCH=1")
        let dir = FileManager.default.temporaryDirectory.appending(path: "vizbench")
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let page = dir.appending(path: "index.html")
        try ("<!doctype html><meta name=viewport content='width=device-width'><body style='margin:0'><script>"
            + Self.script + "</script>").write(to: page, atomically: true, encoding: .utf8)
        let window = UIWindow(frame: UIScreen.main.bounds)
        let web = WKWebView(frame: window.bounds)
        window.addSubview(web)
        window.isHidden = false
        web.loadFileURL(page, allowingReadAccessTo: dir)
        for _ in 0..<50 where web.isLoading { try await Task.sleep(for: .milliseconds(100)) }
        // SPIRAL_VIZ_BENCH_PACED="worker,3,glow;main,3,glow;..." runs each
        // configuration for SPIRAL_VIZ_BENCH_SECONDS at display rate, with a
        // marker between them, so a Time Profiler trace can be cut by phase.
        let env = ProcessInfo.processInfo.environment
        if let paced = env["SPIRAL_VIZ_BENCH_PACED"] {
            let seconds = Double(env["SPIRAL_VIZ_BENCH_SECONDS"] ?? "30") ?? 30
            // Time to attach a profiler to this process first.
            let delay = Double(env["SPIRAL_VIZ_BENCH_DELAY"] ?? "0") ?? 0
            print("VIZBENCH-READY \(Date().timeIntervalSince1970)")
            try await Task.sleep(for: .seconds(delay))
            for config in paced.split(separator: ";") {
                let started = Date()
                let result = try await web.callAsyncJavaScript(
                    "return await paced(spec, s)", arguments: ["spec": String(config), "s": seconds],
                    contentWorld: .page)
                print("VIZBENCH-PACED \(started.timeIntervalSince1970) \(Date().timeIntervalSince1970) " + (result as? String ?? "nil"))
                try await Task.sleep(for: .seconds(5))
            }
        } else if let folder = env["SPIRAL_VIZ_BENCH_SNAPSHOTS"] {
            let result = try await web.callAsyncJavaScript("return await snapshots(2)", contentWorld: .page)
            let shots = try JSONSerialization.jsonObject(with: Data((result as! String).utf8)) as! [String: String]
            for (name, url) in shots {
                let data = Data(base64Encoded: String(url.split(separator: ",")[1]))!
                try data.write(to: URL(fileURLWithPath: folder).appending(path: "pulse-\(name).png"))
            }
        } else {
            let result = try await web.callAsyncJavaScript("return await bench(240)", contentWorld: .page)
            print("VIZBENCH " + (result as? String ?? "nil"))
        }
        window.isHidden = true
    }

    static let script = ##"""

const PULSE = "/**\n * Wave VizRenderer \u2014 pack-shipped canvas module.\n * A mirrored waveform. Each column is the peak of its slice, so transients\n * stay spikes. The slopes between them are blurred, and only peaks that\n * stand clear of their neighbors keep their height, so the line stays\n * spiky without the jagged oscilloscope corners.\n * Contract: export create() \u2192 { render(ctx, frame) }\n */\n\nconst COLUMN_COUNT = 128;\nconst MIRROR = true;\nconst GLOW = 0.6;\nconst ORIENTATION = \"horizontal\";\n\n// Phase per second (0.00032 per frame at 60 fps). Time-based so the idle wave\n// keeps its speed when the frame rate varies with viewport size.\nconst IDLE_SPEED_PER_SECOND = 0.0192;\nconst IDLE_WAVE_FREQ = 180;\nconst IDLE_WAVE_SPREAD = 0.22;\nconst IDLE_WAVE_AMP = 0.22;\nconst IDLE_WAVE_BASE = 0.1;\n\n/** Neighbor span of the blur that rounds the slopes between spikes. */\nconst SMOOTH_RADIUS = 3;\n/** How much of a distinct peak's height survives the blur. */\nconst PEAK_KEEP = 0.9;\n/** A bump has to stand this far above its neighbors before it stays a spike. */\nconst PEAK_PROMINENCE = 0.05;\n/** Cardinal-spline tension. Lower is rounder; higher stays closer to the samples. */\nconst CURVE_TENSION = 0.5;\n/** Outer fraction of the wave that settles into the center line. */\nconst EDGE_TAPER = 0.05;\n/** Spike rise and settle. Short on purpose: each frame is a new slice of audio. */\nconst ATTACK_MS = 22;\nconst RELEASE_MS = 68;\n\n/** One stop per swatch, in palette order, so none of them get blended away. */\nfunction addPaletteStops(gradient, colors) {\n  const swatches = colors && colors.length > 0 ? colors : [\"#888888\"];\n  if (swatches.length === 1) {\n    gradient.addColorStop(0, swatches[0]);\n    gradient.addColorStop(1, swatches[0]);\n    return;\n  }\n  for (let i = 0; i < swatches.length; i++) {\n    gradient.addColorStop(i / (swatches.length - 1), swatches[i]);\n  }\n}\n\n/** Black stage with a faint album-palette tint (theme accent when there's no art), deepest at the bottom. */\nfunction paintBackdrop(ctx, width, height, accent, colors) {\n  ctx.save();\n  ctx.globalAlpha = 1;\n  ctx.shadowBlur = 0;\n  ctx.fillStyle = \"#000000\";\n  ctx.fillRect(0, 0, width, height);\n  const stops = colors && colors.length > 0 ? colors : accent ? [accent] : [];\n  if (stops.length > 0) {\n    // A faint wash of the album palette across the canvas, deepening toward\n    // the bottom.\n    const wash = ctx.createLinearGradient(0, 0, width, 0);\n    stops.forEach((color, i) => {\n      wash.addColorStop(stops.length === 1 ? 0 : i / (stops.length - 1), color);\n    });\n    ctx.globalAlpha = 0.26;\n    ctx.fillStyle = wash;\n    ctx.fillRect(0, 0, width, height);\n    const fade = ctx.createLinearGradient(0, 0, 0, height);\n    fade.addColorStop(0, \"rgba(0, 0, 0, 0.6)\");\n    fade.addColorStop(1, \"rgba(0, 0, 0, 0)\");\n    ctx.globalAlpha = 1;\n    ctx.fillStyle = fade;\n    ctx.fillRect(0, 0, width, height);\n  }\n  ctx.restore();\n}\n\nfunction applyGlow(ctx, glow, color) {\n  if (glow <= 0) return;\n  ctx.shadowBlur = glow * 24;\n  ctx.shadowColor = color;\n}\n\nfunction clearGlow(ctx) {\n  ctx.shadowBlur = 0;\n  ctx.shadowColor = \"transparent\";\n}\n\nfunction idleWaveValue(phase, index, count) {\n  const spread = (index / Math.max(count - 1, 1)) * IDLE_WAVE_SPREAD * count;\n  return (\n    (Math.sin(phase * IDLE_WAVE_FREQ + spread) + 1) * 0.5 * IDLE_WAVE_AMP +\n    IDLE_WAVE_BASE\n  );\n}\n\n/** Loudest sample in each column. Spikes survive; zero-crossing chatter does not. */\nfunction peakEnvelope(source, sampleCount) {\n  const peaks = new Array(sampleCount);\n  const n = source.length;\n  for (let i = 0; i < sampleCount; i++) {\n    const start = Math.floor((i * n) / sampleCount);\n    const end = Math.max(start + 1, Math.floor(((i + 1) * n) / sampleCount));\n    let peak = 0;\n    const last = Math.min(end, n);\n    for (let j = start; j < last; j++) {\n      const value = Math.abs(source[j] ?? 0);\n      if (value > peak) peak = value;\n    }\n    peaks[i] = peak;\n  }\n  return peaks;\n}\n\nfunction blurEnvelope(values, radius) {\n  const n = values.length;\n  const out = new Array(n);\n  for (let i = 0; i < n; i++) {\n    let acc = 0;\n    let weight = 0;\n    for (let k = -radius; k <= radius; k++) {\n      const j = Math.min(n - 1, Math.max(0, i + k));\n      const w = radius + 1 - Math.abs(k);\n      acc += (values[j] ?? 0) * w;\n      weight += w;\n    }\n    out[i] = weight > 0 ? acc / weight : 0;\n  }\n  return out;\n}\n\n/**\n * Blur the body, then lift local peaks back up so the tips stay spiky\n * while the slopes between them stay smooth.\n */\nfunction softenEnvelope(values) {\n  const soft = blurEnvelope(values, SMOOTH_RADIUS);\n  const out = new Array(values.length);\n  for (let i = 0; i < values.length; i++) {\n    const peak = values[i] ?? 0;\n    const prev = values[Math.max(0, i - 1)] ?? peak;\n    const next = values[Math.min(values.length - 1, i + 1)] ?? peak;\n    const prominence = peak - Math.max(prev, next);\n    if (prominence >= PEAK_PROMINENCE) {\n      const keep = Math.min(1, PEAK_KEEP + prominence);\n      out[i] = peak * keep + soft[i] * (1 - keep);\n    } else {\n      out[i] = soft[i];\n    }\n  }\n  return out;\n}\n\nfunction taperEdges(values) {\n  const n = values.length;\n  const edge = Math.max(1, Math.round((n - 1) * EDGE_TAPER));\n  for (let i = 0; i < edge; i++) {\n    const gain = i / edge;\n    values[i] *= gain;\n    values[n - 1 - i] *= gain;\n  }\n  return values;\n}\n\nfunction shapeWaveform(source, sampleCount) {\n  return taperEdges(softenEnvelope(peakEnvelope(source, sampleCount)));\n}\n\n/** Smooth curve through every point, so peaks keep their height. */\nfunction curveThrough(ctx, points) {\n  const n = points.length;\n  if (n === 0) return;\n  ctx.lineTo(points[0].x, points[0].y);\n  if (n === 1) return;\n  const scale = (1 - CURVE_TENSION) / 2;\n  for (let i = 0; i < n - 1; i++) {\n    const p0 = points[Math.max(0, i - 1)];\n    const p1 = points[i];\n    const p2 = points[i + 1];\n    const p3 = points[Math.min(n - 1, i + 2)];\n    ctx.bezierCurveTo(\n      p1.x + (p2.x - p0.x) * scale,\n      p1.y + (p2.y - p0.y) * scale,\n      p2.x - (p3.x - p1.x) * scale,\n      p2.y - (p3.y - p1.y) * scale,\n      p2.x,\n      p2.y,\n    );\n  }\n}\n\nfunction drawWavePath(ctx, samples, width, height, mirror, orientation) {\n  const mid = orientation === \"horizontal\" ? height / 2 : width / 2;\n  const amplitude = (orientation === \"horizontal\" ? height : width) * 0.42;\n  const span = Math.max(samples.length - 1, 1);\n\n  const pointFor = (index, direction) => {\n    const t = index / span;\n    const value = samples[index] ?? 0;\n    const offset = value * amplitude * (direction === \"up\" ? -1 : 1);\n    if (orientation === \"horizontal\") {\n      return { x: t * width, y: mid + offset };\n    }\n    return { x: mid + offset, y: t * height };\n  };\n\n  const upper = [];\n  for (let i = 0; i < samples.length; i++) upper.push(pointFor(i, \"up\"));\n\n  ctx.beginPath();\n  ctx.moveTo(upper[0].x, upper[0].y);\n  curveThrough(ctx, upper);\n\n  if (mirror) {\n    const lower = [];\n    for (let i = samples.length - 1; i >= 0; i--) lower.push(pointFor(i, \"down\"));\n    curveThrough(ctx, lower);\n    ctx.closePath();\n  }\n}\n\nfunction followTargets(display, targets, dt) {\n  if (display.length !== targets.length) {\n    return targets.slice();\n  }\n  const attack = 1 - Math.exp(-dt / ATTACK_MS);\n  const release = 1 - Math.exp(-dt / RELEASE_MS);\n  for (let i = 0; i < targets.length; i++) {\n    const target = targets[i] ?? 0;\n    const blend = target >= display[i] ? attack : release;\n    display[i] += (target - display[i]) * blend;\n  }\n  return display;\n}\n\nfunction create() {\n  let idlePhase = 0;\n  let display = [];\n\n  return {\n    render(ctx, frame) {\n      const sampleCount = COLUMN_COUNT;\n      const mirror = MIRROR;\n      const glow = GLOW;\n      const orientation = ORIENTATION;\n      const colors = frame.trackMetadata.artColors;\n      const { width, height } = frame.size;\n      const dt = Math.min(64, frame.time?.deltaMs ?? 16);\n\n      paintBackdrop(\n        ctx,\n        width,\n        height,\n        frame.theme?.tokens?.[\"color-accent\"],\n        frame.trackMetadata.artColors,\n      );\n\n      let targets = null;\n\n      if (frame.audio.isPlaying && frame.audio.waveform.length > 0) {\n        targets = shapeWaveform(frame.audio.waveform, sampleCount);\n      }\n\n      if (!targets) {\n        if (frame.audio.isPlaying) return;\n\n        targets = new Array(sampleCount);\n        idlePhase += IDLE_SPEED_PER_SECOND * (dt / 1000);\n        for (let i = 0; i < sampleCount; i++) {\n          targets[i] =\n            (idleWaveValue(idlePhase, i, sampleCount) - IDLE_WAVE_BASE) * 2;\n        }\n        taperEdges(targets);\n      }\n\n      display = followTargets(display, targets, dt);\n\n      const gradient =\n        orientation === \"vertical\"\n          ? ctx.createLinearGradient(0, 0, 0, height)\n          : ctx.createLinearGradient(0, 0, width, 0);\n      addPaletteStops(gradient, colors);\n\n      ctx.lineWidth = Math.max(\n        1.5,\n        (orientation === \"horizontal\" ? height : width) * 0.018,\n      );\n      ctx.lineJoin = \"round\";\n      ctx.lineCap = \"round\";\n      ctx.strokeStyle = gradient;\n      ctx.fillStyle = gradient;\n\n      drawWavePath(ctx, display, width, height, mirror, orientation);\n      if (mirror) {\n        ctx.globalAlpha = 0.2 + frame.audio.overallEnergy * 0.34;\n        ctx.fill();\n        ctx.globalAlpha = 1;\n      }\n      applyGlow(ctx, glow, colors[0] ?? \"#888888\");\n      ctx.stroke();\n      clearGlow(ctx);\n    },\n  };\n}\n";
// One frame of audio: a loud, busy waveform so Pulse draws its full wave.
function makeFrame(n, w, h, dpr, glowOff) {
  const waveform = new Float32Array(256);
  for (let i = 0; i < 256; i++) waveform[i] = Math.sin(i * 0.37 + n * 0.21) * 0.7 * Math.sin(i * 0.05 + n * 0.03);
  const frequencies = new Float32Array(128).fill(0.5);
  return {
    audio: { frequencies, waveform, isPlaying: true, overallEnergy: 0.5, bassEnergy: 0.5, midEnergy: 0.5, trebleEnergy: 0.5 },
    time: { elapsedMs: n * 16.7, deltaMs: 16.7 },
    size: { width: w, height: h, dpr },
    theme: { name: "t", tokens: { "color-accent": "#96c836" } },
    flags: { reducedMotion: false },
    trackMetadata: { id: "x", title: "x", album: null, artists: [], artColors: ["#cc1c2c", "#f4dc3c", "#145ccc", "#1ca45c", "#e4ecb4"], images: [] },
  };
}
function makeRenderer(glowOff, stroke) {
  let src = glowOff ? PULSE.replace("const GLOW = 0.6;", "const GLOW = 0;") : PULSE;
  if (stroke === "solid") {
    if (!src.includes("ctx.strokeStyle = gradient;")) throw new Error("Pulse changed: no gradient stroke to swap");
    src = src.replace("ctx.strokeStyle = gradient;", 'ctx.strokeStyle = colors[0] ?? "#888888";');
  }
  if (stroke === "layer") {
    // Same look: a white stroke on a scratch layer, tinted with the gradient
    // (source-in), composited with the glow.
    const target = 'applyGlow(ctx, glow, colors[0] ?? "#888888");\n      ctx.stroke();';
    if (!src.includes(target)) throw new Error("Pulse changed: no stroke to layer");
    src = src.replace(target, `
      const W = ctx.canvas.width, H = ctx.canvas.height;
      const layer = (globalThis.__pulseLayer ||= new OffscreenCanvas(W, H));
      if (layer.width !== W || layer.height !== H) { layer.width = W; layer.height = H; }
      const l = layer.getContext("2d");
      l.setTransform(1, 0, 0, 1, 0, 0);
      l.globalCompositeOperation = "source-over";
      l.clearRect(0, 0, W, H);
      l.setTransform(ctx.getTransform());
      l.lineWidth = ctx.lineWidth; l.lineJoin = "round"; l.lineCap = "round";
      l.strokeStyle = "#ffffff";
      drawWavePath(l, display, width, height, mirror, orientation);
      l.stroke();
      l.globalCompositeOperation = "source-in";
      l.fillStyle = gradient;
      l.fillRect(0, 0, width, height);
      ctx.save();
      ctx.setTransform(1, 0, 0, 1, 0, 0);
      applyGlow(ctx, glow, colors[0] ?? "#888888");
      ctx.drawImage(layer, 0, 0);
      ctx.restore();`);
  }
  return new Function(src + "\nreturn create();")();
}

// The worker shares the page's helpers, so both run the same Pulse.
function workerMain() {
  let canvas, ctx, renderer, cfg;
  onmessage = (e) => {
    const m = e.data;
    if (m.kind === "init") {
      cfg = m; canvas = m.canvas || new OffscreenCanvas(1, 1);
      canvas.width = Math.round(m.w * m.dpr); canvas.height = Math.round(m.h * m.dpr);
      ctx = canvas.getContext("2d"); renderer = makeRenderer(m.glowOff, m.stroke);
      postMessage({ kind: "ready" });
    } else if (m.kind === "frame") {
      const t0 = performance.now();
      if (canvas.width === 0) { canvas.width = Math.round(cfg.w * cfg.dpr); canvas.height = Math.round(cfg.h * cfg.dpr); }
      ctx.setTransform(cfg.dpr, 0, 0, cfg.dpr, 0, 0);
      renderer.render(ctx, makeFrame(m.n, cfg.w, cfg.h, cfg.dpr, cfg.glowOff));
      const t1 = performance.now();
      if (cfg.canvas) {
        // C: the visible canvas itself; it commits when this task ends.
        postMessage({ kind: "done", draw: t1 - t0, transfer: 0 });
        return;
      }
      const bitmap = canvas.transferToImageBitmap();
      const t2 = performance.now();
      postMessage({ kind: "done", draw: t1 - t0, transfer: t2 - t1, bitmap }, [bitmap]);
    }
  };
}
const WORKER_SRC = "const PULSE = " + JSON.stringify(PULSE) + ";\n" + makeFrame + "\n" + makeRenderer + "\n(" + workerMain + ")();";
async function benchWorker(w, h, dpr, glowOff, frames) {
  const url = URL.createObjectURL(new Blob([WORKER_SRC], { type: "text/javascript" }));
  const worker = new Worker(url);
  const display = document.createElement("canvas");
  display.width = Math.round(w * dpr); display.height = Math.round(h * dpr);
  document.body.append(display);
  const dctx = display.getContext("2d");
  await new Promise((r) => { worker.onmessage = () => r(); worker.postMessage({ kind: "init", w, h, dpr, glowOff }); });
  let draw = 0, transfer = 0, blit = 0;
  const start = performance.now();
  for (let n = 0; n < frames; n++) {
    const m = await new Promise((r) => { worker.onmessage = (e) => r(e.data); worker.postMessage({ kind: "frame", n }); });
    const b0 = performance.now();
    dctx.clearRect(0, 0, display.width, display.height);
    dctx.drawImage(m.bitmap, 0, 0);
    m.bitmap.close();
    blit += performance.now() - b0;
    draw += m.draw; transfer += m.transfer;
  }
  const total = performance.now() - start;
  worker.terminate(); display.remove();
  return { draw: draw / frames, transfer: transfer / frames, blit: blit / frames, total: total / frames };
}
async function benchMain(w, h, dpr, glowOff, frames) {
  const display = document.createElement("canvas");
  display.width = Math.round(w * dpr); display.height = Math.round(h * dpr);
  document.body.append(display);
  const ctx = display.getContext("2d");
  const renderer = makeRenderer(glowOff);
  let draw = 0;
  const start = performance.now();
  for (let n = 0; n < frames; n++) {
    const t0 = performance.now();
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    renderer.render(ctx, makeFrame(n, w, h, dpr, glowOff));
    // Read one pixel so the frame's drawing is finished, not just queued.
    ctx.getImageData(0, 0, 1, 1);
    draw += performance.now() - t0;
    await new Promise((r) => setTimeout(r, 0));
  }
  const total = performance.now() - start;
  display.remove();
  return { draw: draw / frames, total: total / frames };
}
// One configuration at display rate for `seconds`, as the app draws: for
// profiling the processes, not for its own timings.
window.paced = async (spec, seconds) => {
  // spec: where,dpr,glow|noglow,fps,grad|solid   where: worker | main | placeholder
  const [where, dprText, glowText, fpsText, stroke] = spec.split(",");
  if (where === "none") {
    // Baseline: the page with nothing drawing.
    await new Promise((r) => setTimeout(r, seconds * 1000));
    return JSON.stringify({ spec, frames: 0, fps: 0, failed: null });
  }
  const dpr = Number(dprText), glowOff = glowText === "noglow", fps = Number(fpsText);
  const w = 360, h = 360;
  const display = document.createElement("canvas");
  display.style.width = w + "px"; display.style.height = h + "px";
  display.width = Math.round(w * dpr); display.height = Math.round(h * dpr);
  document.body.append(display);
  let worker = null, renderer = null, dctx = null, failed = null;
  if (where === "worker" || where === "placeholder") {
    const url = URL.createObjectURL(new Blob([WORKER_SRC], { type: "text/javascript" }));
    worker = new Worker(url);
    worker.onerror = (e) => { failed = e.message || "worker error"; };
    const init = { kind: "init", w, h, dpr, glowOff, stroke };
    const transfer = [];
    if (where === "placeholder") { init.canvas = display.transferControlToOffscreen(); transfer.push(init.canvas); }
    else dctx = display.getContext("2d");
    await new Promise((r) => { worker.onmessage = () => r(); worker.postMessage(init, transfer); });
  } else {
    dctx = display.getContext("2d");
    renderer = makeRenderer(glowOff, stroke);
  }
  const end = performance.now() + seconds * 1000;
  let n = 0, busy = false, vsync = 0;
  const every = Math.max(1, Math.round(60 / fps));
  await new Promise((done) => {
    const tick = () => {
      if (performance.now() > end) return done();
      requestAnimationFrame(tick);
      if (vsync++ % every !== 0 || busy) return;
      n++;
      if (worker) {
        busy = true;
        worker.onmessage = (e) => {
          if (e.data.bitmap) {
            dctx.clearRect(0, 0, display.width, display.height);
            dctx.drawImage(e.data.bitmap, 0, 0);
            e.data.bitmap.close();
          }
          busy = false;
        };
        worker.postMessage({ kind: "frame", n });
      } else {
        dctx.setTransform(dpr, 0, 0, dpr, 0, 0);
        renderer.render(dctx, makeFrame(n, w, h, dpr, glowOff));
      }
    };
    requestAnimationFrame(tick);
  });
  worker?.terminate();
  display.remove();
  return JSON.stringify({ spec, frames: n, fps: n / seconds, failed });
};
// One frame of each stroke variant on a main-thread canvas, as PNG data URLs.
window.snapshots = async (dpr) => {
  const out = {};
  for (const stroke of ["grad", "solid", "layer"]) {
    const c = document.createElement("canvas");
    c.width = 360 * dpr; c.height = 360 * dpr;
    const ctx = c.getContext("2d");
    const renderer = makeRenderer(false, stroke);
    // Let the wave follow the targets for a second, as it would on screen.
    for (let n = 0; n < 60; n++) { ctx.setTransform(dpr, 0, 0, dpr, 0, 0); renderer.render(ctx, makeFrame(n, 360, 360, dpr, false)); }
    out[stroke] = c.toDataURL("image/png");
  }
  return JSON.stringify(out);
};
window.bench = async (frames) => {
  const out = [];
  for (const dpr of [3, 2.5, 2, 1.5]) {
    for (const glowOff of [false, true]) {
      out.push({ where: "worker", dpr, glow: !glowOff, ...(await benchWorker(360, 360, dpr, glowOff, frames)) });
      out.push({ where: "main", dpr, glow: !glowOff, ...(await benchMain(360, 360, dpr, glowOff, frames)) });
    }
  }
  return JSON.stringify(out);
};

"""##
}
