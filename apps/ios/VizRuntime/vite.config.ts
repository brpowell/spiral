// Builds the visualizer runtime the iOS app runs in its locked-down WKWebView
// into `Spiral/Visualizer/VizRuntime.bundle`. Run `apps/ios/scripts/build-viz-runtime.sh`.
// It uses the desktop's toolchain and packages: `libs/viz-runtime` has none of its own.
import { fileURLToPath } from "node:url";

const here = (path: string) => fileURLToPath(new URL(path, import.meta.url));
const desktopModules = here("../../desktop/node_modules");

// No `defineConfig`: this file sits outside apps/desktop, where `vite` resolves.
export default {
  root: here("."),
  base: "./",
  publicDir: false,
  resolve: {
    alias: [
      {
        find: /^@spiral\/viz-runtime$/,
        replacement: here("../../../libs/viz-runtime/src/index.ts"),
      },
      {
        find: /^three$/,
        replacement: `${desktopModules}/three/build/three.module.js`,
      },
      {
        find: /^acorn$/,
        replacement: `${desktopModules}/acorn/dist/acorn.mjs`,
      },
    ],
  },
  build: {
    outDir: here("../Spiral/Visualizer/VizRuntime.bundle"),
    emptyOutDir: true,
    target: "safari17",
    sourcemap: false,
    minify: true,
    modulePreload: false,
    rollupOptions: {
      input: here("host.ts"),
      // A classic script: the app injects it as a user script into its own
      // content world, where there are no modules.
      output: { format: "iife", entryFileNames: "runtime.js" },
    },
  },
  worker: {
    format: "es",
    // A fixed name, so the scheme handler serves a fixed list of files.
    rollupOptions: { output: { entryFileNames: "assets/[name].js" } },
  },
};
