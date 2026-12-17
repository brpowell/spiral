#!/usr/bin/env bash
# Builds the visualizer runtime the app runs in its WKWebView, from libs/viz-runtime and
# apps/ios/VizRuntime, into Spiral/Visualizer/VizRuntime.bundle (build output, not committed).
# Needs the desktop's npm packages: run `npm ci` in apps/desktop first.
set -euo pipefail
ios="$(cd "$(dirname "$0")/.." && pwd)"
desktop="$ios/../desktop"
bundle="$ios/Spiral/Visualizer/VizRuntime.bundle"
if [ ! -d "$desktop/node_modules/vite" ]; then
  echo "error: run npm ci in apps/desktop first" >&2
  exit 1
fi
(cd "$desktop" && npx vite build --config "$ios/VizRuntime/vite.config.ts")
cp "$ios/VizRuntime/index.html" "$bundle/index.html"
# The built-in visualizer: drawn when the computer sends none, or its own fails.
cp "$desktop/src-tauri/packs/builtin/visualizers/spiral.bars/index.js" "$bundle/builtin-bars.js"
echo "built $bundle"
