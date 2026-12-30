import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { BARS_FALLBACK_VISUALIZER } from "./fallbackVisualizer";

const root = join(process.cwd(), "src-tauri/packs/builtin/visualizers");

function builtinSources(): { id: string; source: string }[] {
  return readdirSync(root, { withFileTypes: true })
    .filter((dir) => dir.isDirectory())
    .map((dir) => ({
      id: dir.name,
      source: readFileSync(join(root, dir.name, "index.js"), "utf8"),
    }));
}

function manifest(id: string): { children: { kind: string; entry: string }[] } {
  return JSON.parse(readFileSync(join(root, id, "viz.json"), "utf8"));
}

describe("builtin visualizers", () => {
  // WebKit draws 2D canvas on the CPU, which costs far more energy on iOS.
  it("draw with WebGL", () => {
    for (const { id } of builtinSources()) {
      const kinds = manifest(id).children.map((layer) => layer.kind);
      expect(kinds, id).toEqual(["webgl"]);
    }
  });

  // The fallback names the layer kind itself, and the wrong one can't start.
  it("load Bars the way its manifest does when used as the fallback", () => {
    expect(BARS_FALLBACK_VISUALIZER.children).toEqual(
      manifest("spiral.bars").children,
    );
  });

  // Frame rate follows render cost (viewport size) on WebKitGTK, so a fixed
  // per-frame step made idle animations fast when small and slow when large.
  it("advance idle animation by elapsed time, not per frame", () => {
    const sources = builtinSources();
    expect(sources.length).toBeGreaterThanOrEqual(4);
    for (const { id, source } of sources) {
      const steps = source.match(/idlePhase\s*\+=[^;]*;/g) ?? [];
      for (const step of steps) {
        expect(step, `${id}: ${step}`).toMatch(/\bdt\b/);
      }
    }
  });
});
