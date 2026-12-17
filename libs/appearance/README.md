# spiral-appearance

Theme colour derivation for every Spiral client. A `theme@1` authors only its page, ink, accent, danger and
(optionally) alert colours; this crate derives the rest: surface and text ladders, chrome and gradient stops,
washes, borders, the accent label, and the label colours that keep 4.5:1 contrast.

```rust
let tokens = spiral_appearance::ThemeTokens::from_pairs([
    ("color-bg", "#1a1c12"),
    ("color-text-primary", "#eee8d4"),
    ("color-accent", "#96c836"),
    ("color-danger", "#e07868"),
])?;
let palette = spiral_appearance::derive(&tokens)?;
assert_eq!(palette.surface.hex(), "#24261b");
```

`Palette::derived()` lists the derived colours under the desktop's CSS custom property names.

## The spec

`tests/spec.json` holds one case per built-in theme plus edge cases. `tests/spec.rs` checks the crate against it
byte for byte and fails if a built-in theme in `apps/desktop/src-tauri/packs/builtin/themes` has no case.

The expected values came from the desktop's CSS `color-mix()` and `accessibleColor.ts`, resolved by WebKit,
before the desktop switched to this crate. Both are gone now, so the spec is the contract: change it only on
purpose, and check new values by hand.

### Regenerating it

The generator reads the desktop's old colour code, so run it in a checkout of `b476b8e1`, the last commit with
that code. It needs macOS (for WKWebView) and `npm ci` in `apps/desktop`. From that checkout's root, with this
folder copied in:

```bash
node libs/appearance/tests/generate/build-page.mjs
swiftc -O libs/appearance/tests/generate/wkeval.swift -o target/wkeval
target/wkeval target/appearance-spec/index.html > libs/appearance/tests/spec.json
```

`build-page.mjs` writes a page that inlines the desktop's `theme.css` and bundles its colour code. `wkeval` loads it
in WKWebView and prints the spec. Edge cases live in `tests/generate/page.js`.

Use WebKit, not Chromium. Chromium drops the hue of low-chroma sRGB colours in `color-mix(in oklch)`, so its
surface ladder takes the ink's hue. Sprig Dark's surface comes out `#28251a` there and `#24261b` in WebKit.

## Visualizer colours from album art

`art_palette(rgba, width, height, accent)` gives the colours a visualizer's `trackMetadata.artColors` carries:
up to five swatches from the art, or shades of the theme's accent (`default_palette`) when the art has none
usable. Art larger than `ART_SAMPLE_SIDE` (128 px) on its longest side is sampled down first, so the work is the
same for any cover.

The swatches are picked as node-vibrant 4.0.4 picks them (its MMCQ quantizer and default generator are ported in
`src/art.rs`, MIT, attributed there and in the desktop NOTICE), then ordered and evened out as the desktop's old
`extractPaletteFromImageUrl` did. The desktop now calls this crate (`art_palette_swatches`), so the spec is the
contract: `tests/art_spec.json` holds what node-vibrant and that code gave for fixed pixels, and
`tests/art_spec.rs` checks the crate against it byte for byte.

To regenerate it, use a checkout of `a8fb9f5e`, the last commit where the desktop used node-vibrant, with `npm ci`
in `apps/desktop`. From its root:

```bash
D=apps/desktop G=libs/appearance/tests/generate/art
NODE_PATH=$D/node_modules $D/node_modules/.bin/esbuild $G/generate.mjs --bundle --platform=node --format=esm \
  --alias:@=$D/src --alias:node-vibrant/browser=./$G/vibrant-stub.mjs --outfile=target/art-spec.mjs
node target/art-spec.mjs   # then put its art and defaults into tests/art_spec.json
```
