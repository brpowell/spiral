// Runs inside the page `build-page.mjs` writes. `desktop` is the bundled desktop
// code and `BUILTINS` the built-in themes' colour tokens.

/* global desktop, BUILTINS */

// Edge cases the built-in themes do not reach.
const SYNTHETIC = [
  {
    name: "synthetic.shorthand-light",
    about: "#rgb tokens, dark page, bright yellow accent",
    tokens: {
      "color-bg": "#111",
      "color-text-primary": "#eee",
      "color-accent": "#fc0",
      "color-danger": "#c00",
    },
  },
  {
    name: "synthetic.uppercase-dark",
    about: "upper-case hex, deep blue accent that needs lifting toward white",
    tokens: {
      "color-bg": "#101820",
      "color-text-primary": "#F0F0F0",
      "color-accent": "#0000FF",
      "color-danger": "#FF00FF",
    },
  },
  {
    name: "synthetic.black-white",
    about: "achromatic everything: hue comes from the other side of each mix",
    tokens: {
      "color-bg": "#000000",
      "color-text-primary": "#ffffff",
      "color-accent": "#ffffff",
      "color-danger": "#ff0000",
      "color-alert-info": "#808080",
      "color-alert-success": "#00ff00",
      "color-alert-warning": "#ffff00",
    },
  },
  {
    name: "synthetic.mid-grey",
    about: "mid-tone page: the selected label cannot reach 4.5:1 toward white",
    tokens: {
      "color-bg": "#767676",
      "color-text-primary": "#ffffff",
      "color-accent": "#8899aa",
      "color-danger": "#ff6666",
    },
  },
  {
    name: "synthetic.light-grey-ink",
    about: "light page with weak ink: muted text needs extra ink",
    tokens: {
      "color-bg": "#e8e8e8",
      "color-text-primary": "#8a8a8a",
      "color-accent": "#3366cc",
      "color-danger": "#cc3333",
    },
  },
];

// Every derived colour, as the CSS spells it today. `var(--x)` reads the
// derived custom property; the rest are mixes the CSS writes inline in a
// gradient or in `:root` only.
const DERIVED = {
  "color-surface": "var(--color-surface)",
  "color-surface-raised": "var(--color-surface-raised)",
  "color-border": "var(--color-border)",
  "color-chrome": "var(--color-chrome)",
  "color-rail-end":
    "color-mix(in oklch, var(--color-surface-raised) 50%, var(--color-surface))",
  "color-raised-sheen": "color-mix(in oklch, white 8%, var(--color-surface))",
  "color-text-secondary": "var(--color-text-secondary)",
  "color-text-muted": "var(--color-text-muted)",
  "color-accent-muted": "var(--color-accent-muted)",
  "color-accent-text": "var(--color-accent-text)",
  "color-danger-bg": "var(--color-danger-bg)",
  "color-danger-border": "var(--color-danger-border)",
  "color-interactive-hover": "var(--color-interactive-hover)",
  "color-interactive-selected": "var(--color-interactive-selected)",
  "color-control": "var(--color-control)",
  "color-control-border": "var(--color-control-border)",
  "color-control-hover": "var(--color-control-hover)",
  "color-control-border-hover": "var(--color-control-border-hover)",
  "color-alert-info-bg": "var(--color-alert-info-bg)",
  "color-alert-info-border": "var(--color-alert-info-border)",
  "color-alert-success-bg": "var(--color-alert-success-bg)",
  "color-alert-success-border": "var(--color-alert-success-border)",
  "color-alert-warning-bg": "var(--color-alert-warning-bg)",
  "color-alert-warning-border": "var(--color-alert-warning-border)",
  "scrollbar-thumb-bg":
    "color-mix(in srgb, var(--color-text-secondary) 35%, var(--color-surface-raised))",
  "scrollbar-thumb-hover-bg":
    "color-mix(in srgb, var(--color-text-secondary) 55%, var(--color-surface-raised))",
};

// Mixes component CSS wrote inline before they became tokens, as it spelled
// them at dff1f625: SidebarChrome.css, PlaylistIconPicker.css and
// HostQrCode.css. A function takes the theme's appearance, for the QR card's
// `:root[data-appearance="light"]` rules.
const qrCard = (light) =>
  `color-mix(in oklch, var(--color-accent) ${light ? 4 : 6}%, #fff)`;
const COMPONENT = {
  "color-text-label":
    "color-mix(in oklch, var(--color-text-primary) 75%, var(--color-bg))",
  "color-interactive-selected-strong":
    "color-mix(in srgb, var(--color-accent) 24%, transparent)",
  "color-interactive-selected-strong-hover":
    "color-mix(in srgb, var(--color-accent) 34%, transparent)",
  "color-qr-module": "color-mix(in oklch, var(--color-accent) 65%, #000)",
  "color-qr-module-end":
    "color-mix(in oklch, var(--color-accent) 22%, #05050a)",
  "color-qr-card": (light) => qrCard(light),
  "color-qr-card-top": (light) =>
    `color-mix(in oklch, ${qrCard(light)} 40%, #fff)`,
  "color-qr-card-bottom": (light) =>
    `color-mix(in oklch, ${qrCard(light)} 90%, #000)`,
  "color-qr-edge": (light) =>
    `color-mix(in oklch, color-mix(in oklch, ${qrCard(light)} ${light ? 82 : 62}%, #000) 85%, var(--color-accent))`,
  "color-qr-lift": (light) =>
    light
      ? "color-mix(in oklch, var(--color-accent) 25%, rgb(0 0 0 / 30%))"
      : "rgb(0 0 0 / 55%)",
};

// CSS Color 4 conversions, the ones the browser uses.
function oklabToLinearSrgb(L, a, b) {
  const l = (L + 0.3963377773761749 * a + 0.2158037573099136 * b) ** 3;
  const m = (L - 0.1055613458156586 * a - 0.0638541728258133 * b) ** 3;
  const s = (L - 0.0894841775298119 * a - 1.2914855480194092 * b) ** 3;
  return [
    4.0767416360759583 * l - 3.3077115392580629 * m + 0.2309699031821043 * s,
    -1.2684379732850315 * l + 2.6097573492876882 * m - 0.341319376002657 * s,
    -0.0041960761386756 * l - 0.7034186179359363 * m + 1.7076146940746117 * s,
  ];
}

function gamma(c) {
  const sign = c < 0 ? -1 : 1;
  const abs = Math.abs(c);
  return abs > 0.0031308
    ? sign * (1.055 * abs ** (1 / 2.4) - 0.055)
    : 12.92 * c;
}

// `[r, g, b, alpha]` in gamma-encoded sRGB, unclipped.
function parseComputed(text) {
  const num = (v) => (v === "none" ? 0 : Number.parseFloat(v));
  let m = /^oklch\(([^)]*)\)$/.exec(text);
  if (m) {
    const [body, alpha] = m[1].split("/");
    const [L, C, H] = body.trim().split(/\s+/).map(num);
    const h = (H * Math.PI) / 180;
    const lin = oklabToLinearSrgb(L, C * Math.cos(h), C * Math.sin(h));
    return [...lin.map(gamma), alpha === undefined ? 1 : num(alpha.trim())];
  }
  m = /^color\(srgb ([^)]*)\)$/.exec(text);
  if (m) {
    const [body, alpha] = m[1].split("/");
    const [r, g, b] = body.trim().split(/\s+/).map(num);
    return [r, g, b, alpha === undefined ? 1 : num(alpha.trim())];
  }
  m = /^rgba?\(([^)]*)\)$/.exec(text);
  if (m) {
    const [r, g, b, a] = m[1]
      .split(/[\s,/]+/)
      .filter(Boolean)
      .map(num);
    return [r / 255, g / 255, b / 255, a === undefined ? 1 : a];
  }
  throw new Error(`unparsed colour ${text}`);
}

function toHex([r, g, b, a]) {
  const byte = (c) =>
    Math.round(Math.min(1, Math.max(0, c)) * 255)
      .toString(16)
      .padStart(2, "0");
  return `#${byte(r)}${byte(g)}${byte(b)}${a < 1 ? byte(a) : ""}`;
}

function run({ name, about, tokens }) {
  const resolved = desktop.mergeThemeTokens(tokens);
  const scope = document.createElement("div");
  scope.className = "theme-derived";
  for (const [key, value] of Object.entries(resolved)) {
    if (key.startsWith("color-")) scope.style.setProperty(`--${key}`, value);
  }
  const probe = document.createElement("span");
  scope.appendChild(probe);
  document.body.appendChild(scope);

  const colors = {};
  const raw = {};
  const light =
    desktop.windowAppearanceForBackground(resolved["color-bg"]) === "light";
  const component = Object.entries(COMPONENT).map(([key, expr]) => [
    key,
    typeof expr === "function" ? expr(light) : expr,
  ]);
  for (const [key, expr] of [...Object.entries(DERIVED), ...component]) {
    probe.style.color = "";
    probe.style.color = expr;
    const text = getComputedStyle(probe).color;
    raw[key] = text;
    colors[key] = toHex(parseComputed(text));
  }
  scope.remove();

  const bg = resolved["color-bg"];
  const ink = resolved["color-text-primary"];
  const appearance = desktop.windowAppearanceForBackground(bg);
  colors["color-text-muted-on-raised"] = desktop.accessibleMutedOnRaised(
    bg,
    ink,
  );
  colors["color-interactive-selected-text"] = desktop.accessibleSelectedText(
    bg,
    ink,
    resolved["color-accent"],
    appearance,
  );

  return {
    name,
    ...(about ? { about } : {}),
    tokens,
    expect: {
      appearance,
      colors: Object.fromEntries(Object.entries(colors).sort()),
    },
    raw,
  };
}

const cases = [...BUILTINS, ...SYNTHETIC].map(run);
const spec = {
  about: [
    "Theme colour derivation as the desktop app computed it, one case per theme.",
    "Written by tests/generate in WKWebView, the engine the desktop runs in on macOS:",
    "WebKit resolved every color-mix() in",
    "apps/desktop/src/styles/theme.css and clipped the result to sRGB; the two",
    "contrast fixes ran from apps/desktop/src/lib/ui/accessibleColor.ts.",
    "Missing alert tokens fall back to Obsidian's, as mergeThemeTokens does.",
    "Colours with alpha below 1 are #rrggbbaa.",
  ],
  cases: cases.map(({ raw, ...rest }) => rest),
};
document.getElementById("out").textContent = JSON.stringify(spec, null, 2);
window.SPEC_RAW = cases.map(({ name, raw }) => ({ name, raw }));
