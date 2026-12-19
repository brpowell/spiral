import type { SandboxedVizRendererOptions } from "@spiral/viz-runtime";
import { getDesktopPlatform } from "@/lib/windows/windowChrome";
import { readVizLayerSource } from "./packVizLayerLoader";

/**
 * What the desktop gives every visualizer sandbox: pack source read from the
 * installed pack, and WebGL starts taking turns on Linux.
 *
 * WebKitGTK aborts the whole web process when two worker threads create WebGL
 * contexts at the same moment. Several visualizer workers start together
 * whenever a grid of previews renders, so on Linux their WebGL setup takes
 * turns. WebKit on macOS is not affected.
 */
export function desktopSandboxHost(): Pick<
  SandboxedVizRendererOptions,
  "loadSource" | "serializeWebglInit"
> {
  return {
    loadSource: async (visualizerId, entry) =>
      (await readVizLayerSource(visualizerId, entry)).source,
    serializeWebglInit: getDesktopPlatform() === "linux",
  };
}
