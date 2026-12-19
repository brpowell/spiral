// Builds the page that writes `tests/spec.json` from the desktop's own colour code.
//
// Run it in a checkout of b476b8e1, the desktop before it used this crate (see the README).
// The page inlines `apps/desktop/src/styles/theme.css` and bundles the desktop's
// `accessibleColor.ts` and `theme.ts`, so the expected values are whatever the
// app computes today: the browser resolves every `color-mix()`, and the two
// contrast fixes run as the app runs them. Needs `npm ci` in `apps/desktop`.
//
//   node libs/appearance/tests/generate/build-page.mjs
//
// then read the page in WKWebView, the engine the desktop runs in on macOS:
//
//   swiftc -O libs/appearance/tests/generate/wkeval.swift -o target/wkeval
//   target/wkeval target/appearance-spec/index.html > libs/appearance/tests/spec.json
//
// Not Chromium: it drops the hue of low-chroma sRGB colours when it converts
// them to oklch, so its surface ladder takes the ink's hue (Sprig Dark's
// surface comes out #28251a where WebKit gives #24261b).

import { createRequire } from "node:module";
import { mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const repo = resolve(here, "../../../..");
const desktop = join(repo, "apps/desktop");
const esbuild = createRequire(join(desktop, "package.json"))("esbuild");

const builtinDir = join(desktop, "src-tauri/packs/builtin/themes");
const builtins = readdirSync(builtinDir)
  .sort()
  .map((dir) => {
    const theme = JSON.parse(
      readFileSync(join(builtinDir, dir, "theme.json"), "utf8"),
    );
    const tokens = Object.fromEntries(
      Object.entries(theme.tokens).filter(([key]) => key.startsWith("color-")),
    );
    return { name: dir, tokens };
  });

const bundle = await esbuild.build({
  stdin: {
    contents: `
      export { accessibleMutedOnRaised, accessibleSelectedText } from "@/lib/ui/accessibleColor";
      export { mergeThemeTokens, windowAppearanceForBackground } from "@/lib/theme/theme";
    `,
    resolveDir: desktop,
    loader: "ts",
  },
  bundle: true,
  format: "iife",
  globalName: "desktop",
  write: false,
  plugins: [
    {
      name: "at-alias",
      setup(build) {
        build.onResolve({ filter: /^@\// }, async (args) =>
          build.resolve(`./src/${args.path.slice(2)}`, {
            kind: args.kind,
            resolveDir: desktop,
          }),
        );
      },
    },
  ],
});

const css = readFileSync(join(desktop, "src/styles/theme.css"), "utf8");
const page = readFileSync(join(here, "page.js"), "utf8");

const out = join(repo, "target/appearance-spec");
mkdirSync(out, { recursive: true });
writeFileSync(
  join(out, "index.html"),
  `<!doctype html>
<meta charset="utf-8">
<title>appearance spec</title>
<style>${css}</style>
<script>${bundle.outputFiles[0].text}</script>
<script>const BUILTINS = ${JSON.stringify(builtins)};</script>
<pre id="out"></pre>
<script>${page}</script>
`,
);
console.log(join(out, "index.html"));
