import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { silentAudio } from "../analyserFrame";
import type { VizFrame } from "../frame";
import { EMPTY_VIZ_TRACK } from "../track";
import {
  MAX_WORKER_ERROR_LENGTH,
  SandboxedVizRenderer,
  cleanWorkerText,
  parseWorkerMessage,
} from "./SandboxedVizRenderer";
import {
  FATAL_BUDGET_MS,
  WEBGL_FATAL_BUDGET_MS,
  WEBGL_INIT_BUDGET_MS,
  type HostToWorkerMessage,
} from "./protocol";

class FakeBitmap {
  closed = false;
  constructor(
    readonly width: number,
    readonly height: number,
  ) {}
  close() {
    this.closed = true;
  }
}

/** Stands in for the worker; tests answer for it. */
class FakeWorker {
  static last: FakeWorker | null = null;
  onmessage: ((event: { data: unknown }) => void) | null = null;
  onerror: ((event: { message: string }) => void) | null = null;
  posted: HostToWorkerMessage[] = [];
  terminated = false;
  readyLabel: string | null = null;
  constructor() {
    FakeWorker.last = this;
  }
  postMessage(msg: HostToWorkerMessage) {
    this.posted.push(msg);
    if (msg.type === "init") {
      const label = this.readyLabel ?? msg.layerLabel;
      queueMicrotask(() => this.send({ type: "ready", layerLabel: label }));
    }
  }
  terminate() {
    this.terminated = true;
  }
  send(data: unknown) {
    this.onmessage?.({ data });
  }
  lastFrameSeq(): number {
    const frames = this.posted.filter((m) => m.type === "frame");
    const last = frames.at(-1);
    if (!last || last.type !== "frame") throw new Error("no frame posted");
    return last.seq;
  }
}

function displayCanvas() {
  const canvas = { width: 0, height: 0 } as HTMLCanvasElement;
  const ctx = {
    canvas,
    setTransform: vi.fn(),
    clearRect: vi.fn(),
    drawImage: vi.fn(),
  };
  canvas.getContext = (() => ctx) as unknown as HTMLCanvasElement["getContext"];
  return { canvas, ctx };
}

const SOURCE = "export function create() { return { render() {} }; }";

function frame(): VizFrame {
  return {
    audio: silentAudio(true),
    time: { elapsedMs: 0, deltaMs: 16 },
    size: { width: 100, height: 50, dpr: 1 },
    theme: { name: "Test", tokens: {} },
    flags: { reducedMotion: false },
    trackMetadata: EMPTY_VIZ_TRACK,
  };
}

async function start(
  loadSource: (id: string, entry: string) => Promise<string> = async () =>
    SOURCE,
  onTerminated?: (reason: string) => void,
  extra: { engine?: "canvas2d" | "webgl"; onFrame?: () => void } = {},
) {
  const { canvas, ctx } = displayCanvas();
  const sandbox = await SandboxedVizRenderer.create({
    canvas,
    visualizerId: "test.viz",
    entry: "index.js",
    loadSource,
    engine: extra.engine ?? "canvas2d",
    width: 100,
    height: 50,
    dpr: 1,
    onTerminated,
    onFrame: extra.onFrame,
  });
  return { sandbox, ctx, worker: FakeWorker.last! };
}

beforeEach(() => {
  vi.stubGlobal("Worker", FakeWorker);
  vi.stubGlobal("ImageBitmap", FakeBitmap);
  vi.stubGlobal(
    "OffscreenCanvas",
    class {
      constructor(
        readonly width: number,
        readonly height: number,
      ) {}
    },
  );
  vi.spyOn(console, "error").mockImplementation(() => {});
});

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  FakeWorker.last = null;
});

describe("SandboxedVizRenderer source loading", () => {
  it("runs what the host's loader returns, by id and entry", async () => {
    const loadSource = vi.fn(async () => SOURCE);
    const { worker } = await start(loadSource);
    expect(loadSource).toHaveBeenCalledWith("test.viz", "index.js");
    const init = worker.posted[0];
    expect(init?.type === "init" && init.source).toBe(SOURCE);
  });

  it("still guards loaded source: no loader can get eval past it", async () => {
    await expect(start(async () => 'eval("1")')).rejects.toThrow();
    expect(FakeWorker.last).toBeNull();
  });

  it("refuses a loader that returns something other than text", async () => {
    await expect(
      start(async () => ({ toString: () => SOURCE }) as unknown as string),
    ).rejects.toThrow(/not text/);
  });
});

describe("SandboxedVizRenderer worker messages", () => {
  it("cuts worker error text short and strips control characters", () => {
    const long = `bad\u0000\u001b[31m${"x".repeat(5000)}`;
    const parsed = parseWorkerMessage({ type: "error", message: long }, "l");
    expect(parsed?.type).toBe("error");
    const message = parsed?.type === "error" ? parsed.message : "";
    expect(message.length).toBe(MAX_WORKER_ERROR_LENGTH + 1);
    expect(message).not.toMatch(/[\u0000-\u001f]/);
    expect(cleanWorkerText("fine")).toBe("fine");
  });

  it("strips line separators and bidi controls", () => {
    const forged = "a\u2028b\u2029c\u202ed\u2066e\u2069f\u202ag";
    expect(cleanWorkerText(forged)).toBe("a b c d e f g");
  });

  it("drops extra fields and refuses forged shapes", () => {
    expect(
      parseWorkerMessage({ type: "ready", layerLabel: "l", extra: 1 }, "l"),
    ).toEqual({ type: "ready", layerLabel: "l" });
    expect(
      parseWorkerMessage({ type: "ready", layerLabel: "other" }, "l"),
    ).toBe(null);
    expect(
      parseWorkerMessage(
        { type: "rendered", seq: 1.5, bitmap: new FakeBitmap(1, 1) },
        "l",
      ),
    ).toBeNull();
    expect(parseWorkerMessage({ type: "error", message: 42 }, "l")).toBeNull();
    expect(parseWorkerMessage({ type: "post", to: "native" }, "l")).toBeNull();
    expect(parseWorkerMessage("ready", "l")).toBeNull();
  });

  it("terminates on a ready message for another layer", async () => {
    FakeWorker.last = null;
    const original = FakeWorker.prototype.postMessage;
    vi.spyOn(FakeWorker.prototype, "postMessage").mockImplementation(function (
      this: FakeWorker,
      msg,
    ) {
      this.readyLabel = "someone.else/index.js";
      original.call(this, msg);
    });
    await expect(start()).rejects.toThrow(/malformed/);
  });

  it("terminates when a bitmap is bigger than the canvas it was given", async () => {
    const onTerminated = vi.fn();
    const { sandbox, worker } = await start(undefined, onTerminated);
    sandbox.postFrame(frame());
    const big = new FakeBitmap(101, 50);
    worker.send({ type: "rendered", seq: worker.lastFrameSeq(), bitmap: big });
    expect(onTerminated).toHaveBeenCalledWith(
      expect.stringContaining("pixel budget"),
    );
    expect(big.closed).toBe(true);
    expect(worker.terminated).toBe(true);
  });

  it("blits a bitmap that fits", async () => {
    const onTerminated = vi.fn();
    const { sandbox, worker, ctx } = await start(undefined, onTerminated);
    sandbox.postFrame(frame());
    worker.send({
      type: "rendered",
      seq: worker.lastFrameSeq(),
      bitmap: new FakeBitmap(100, 50),
    });
    expect(ctx.drawImage).toHaveBeenCalledTimes(1);
    expect(onTerminated).not.toHaveBeenCalled();
  });

  it("passes a cleaned worker error to the host", async () => {
    const onTerminated = vi.fn();
    const { worker } = await start(undefined, onTerminated);
    worker.send({ type: "error", message: `boom\n${"y".repeat(2000)}` });
    const reason = onTerminated.mock.calls[0]?.[0] as string;
    expect(reason.startsWith("boom ")).toBe(true);
    expect(reason.length).toBeLessThanOrEqual(MAX_WORKER_ERROR_LENGTH + 1);
  });

  it("cleans an error thrown outside the worker's handler too", async () => {
    // A pack's `setTimeout(() => { throw ... })` reaches worker.onerror.
    const onTerminated = vi.fn();
    const { worker } = await start(undefined, onTerminated);
    worker.onerror?.({ message: `boom\u2028\u202e${"z".repeat(5000)}` });
    const reason = onTerminated.mock.calls[0]?.[0] as string;
    expect(reason.startsWith("boom  ")).toBe(true);
    expect(reason).not.toMatch(/[\u2028\u202e]/);
    expect(reason.length).toBe(MAX_WORKER_ERROR_LENGTH + 1);
  });

  it("reports each frame that reaches the screen, not each frame sent", async () => {
    const onFrame = vi.fn();
    const { sandbox, worker } = await start(undefined, undefined, { onFrame });
    sandbox.postFrame(frame());
    sandbox.postFrame(frame());
    expect(onFrame).not.toHaveBeenCalled();
    worker.send({
      type: "rendered",
      seq: worker.lastFrameSeq(),
      bitmap: new FakeBitmap(100, 50),
    });
    expect(onFrame).toHaveBeenCalledTimes(1);
  });
});

describe("SandboxedVizRenderer first-frame grace", () => {
  it("gives a WebGL first frame the init budget, later frames the fatal one", async () => {
    vi.useFakeTimers({ toFake: ["performance", "setInterval", "setTimeout"] });
    const onTerminated = vi.fn();
    const { sandbox, worker } = await start(undefined, onTerminated, {
      engine: "webgl",
    });

    // A cold first frame slower than the fatal budget but inside init's.
    sandbox.postFrame(frame());
    vi.advanceTimersByTime(WEBGL_FATAL_BUDGET_MS * 2);
    expect(onTerminated).not.toHaveBeenCalled();
    worker.send({
      type: "rendered",
      seq: worker.lastFrameSeq(),
      bitmap: new FakeBitmap(100, 50),
    });
    expect(onTerminated).not.toHaveBeenCalled();

    // The next one gets the normal fatal budget.
    sandbox.postFrame(frame());
    vi.advanceTimersByTime(WEBGL_FATAL_BUDGET_MS * 2);
    expect(onTerminated).toHaveBeenCalledWith(
      expect.stringContaining("watchdog"),
    );
  });

  it("still kills a first frame that outlasts the init budget", async () => {
    vi.useFakeTimers({ toFake: ["performance", "setInterval", "setTimeout"] });
    const onTerminated = vi.fn();
    const { sandbox } = await start(undefined, onTerminated, {
      engine: "webgl",
    });
    sandbox.postFrame(frame());
    vi.advanceTimersByTime(WEBGL_INIT_BUDGET_MS + 100);
    expect(onTerminated).toHaveBeenCalledWith(
      expect.stringContaining("watchdog"),
    );
  });

  it("gives a canvas 2d first frame only the fatal budget", async () => {
    vi.useFakeTimers({ toFake: ["performance", "setInterval", "setTimeout"] });
    const onTerminated = vi.fn();
    const { sandbox } = await start(undefined, onTerminated);
    sandbox.postFrame(frame());
    vi.advanceTimersByTime(FATAL_BUDGET_MS * 2);
    expect(onTerminated).toHaveBeenCalledWith(
      expect.stringContaining("watchdog"),
    );
  });
});
