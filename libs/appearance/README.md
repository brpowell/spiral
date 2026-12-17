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
