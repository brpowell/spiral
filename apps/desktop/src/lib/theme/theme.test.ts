// @vitest-environment happy-dom
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  DERIVED_THEME_COLOR_KEYS,
  type Theme,
  type ThemePalette,
} from "@/types/theme";
import {
  DEFAULT_THEME_ID,
  OBSIDIAN_DEFAULT_TOKENS,
  applyTheme,
  findThemeById,
  mergeThemeTokens,
  resolveActiveThemeId,
  resolveThemeTokens,
  stripDerivedThemeTokens,
} from "./theme";
import { clearThemePalettes, loadThemePalettes } from "./themePalette";
import { resolveFontStack } from "@/lib/ui/fonts";

/** `libs/appearance/tests/spec.json`: what the Rust derivation returns. */
const SPEC = JSON.parse(
  readFileSync(
    join(process.cwd(), "../../libs/appearance/tests/spec.json"),
    "utf8",
  ),
) as {
  cases: {
    name: string;
    tokens: Record<string, string>;
    expect: ThemePalette;
  }[];
};

function specCase(name: string) {
  return SPEC.cases.find((c) => c.name === name)!;
}

/** Stands in for `derive_theme_palettes`, answering from the spec. */
const deriveThemePalettes = vi.hoisted(() =>
  vi.fn<
    (tokens: Record<string, string>[]) => Promise<(ThemePalette | null)[]>
  >(),
);
vi.mock("@/lib/tauri", () => ({ deriveThemePalettes }));

function answerFromSpec(tokens: Record<string, string>[]) {
  return Promise.resolve(
    tokens.map((input) => {
      const match = SPEC.cases.find((c) =>
        [
          "color-bg",
          "color-text-primary",
          "color-accent",
          "color-danger",
        ].every((key) => c.tokens[key] === input[key]),
      );
      return match ? match.expect : null;
    }),
  );
}

function makeTheme(id: string, name: string): Theme {
  const parts = id.split(".");
  const publisherId = parts.length >= 3 ? parts[0]! : "spiral";
  return {
    id,
    name,
    author: "Spiral",
    description: "",
    publisherId,
    version: "1.0.0",
    zone: "builtin",
    mutable: false,
    tokens: {
      ...specCase("spiral.sprig-dark").tokens,
      "color-alert-info": "#9aa8e8",
      "color-alert-success": "#7fd492",
      "color-alert-warning": "#e8c57b",
      "font-ui": "system-ui",
    },
  };
}

const themes: Theme[] = [
  makeTheme("spiral.theme.obsidian", "Obsidian"),
  makeTheme("spiral.theme.sprig-dark", "Sprig Dark"),
  makeTheme("spiral.theme.parchment", "Parchment"),
  makeTheme("spiral.theme.noir", "Noir"),
  makeTheme("spiral.theme.grove", "Grove"),
];

describe("findThemeById", () => {
  it("finds by stable id", () => {
    expect(findThemeById(themes, "spiral.theme.parchment")?.name).toBe(
      "Parchment",
    );
  });

  it("does not match display name", () => {
    expect(findThemeById(themes, "Parchment")).toBeUndefined();
  });
});

describe("resolveActiveThemeId", () => {
  it("keeps an existing id", () => {
    expect(resolveActiveThemeId(themes, "spiral.theme.grove")).toBe(
      "spiral.theme.grove",
    );
  });

  it("falls back to default for unknown values", () => {
    expect(resolveActiveThemeId(themes, "not-a-theme")).toBe(DEFAULT_THEME_ID);
    expect(resolveActiveThemeId(themes, "Obsidian")).toBe(DEFAULT_THEME_ID);
    expect(resolveActiveThemeId(themes, "obsidian")).toBe(DEFAULT_THEME_ID);
  });

  it("defaults to spiral.theme.sprig-dark", () => {
    expect(DEFAULT_THEME_ID).toBe("spiral.theme.sprig-dark");
  });
});

describe("mergeThemeTokens / applyTheme", () => {
  beforeEach(() => {
    clearThemePalettes();
    deriveThemePalettes.mockReset();
    deriveThemePalettes.mockImplementation(answerFromSpec);
  });

  afterEach(() => {
    document.documentElement.style.cssText = "";
    document.documentElement.classList.remove("theme-transition");
    delete document.documentElement.dataset.appearance;
    document.getElementById("spiral-theme-transition")?.remove();
  });

  function themeLike(name: string): Theme {
    const theme = makeTheme("core.test", "Test");
    theme.tokens = { ...specCase(name).tokens, "font-ui": "inter" };
    return theme;
  }

  it("fills authorable tokens from Obsidian defaults", () => {
    const merged = mergeThemeTokens({ "color-bg": "#000" });
    expect(merged["color-accent"]).toBe(
      OBSIDIAN_DEFAULT_TOKENS["color-accent"],
    );
    expect(merged["color-danger"]).toBe(
      OBSIDIAN_DEFAULT_TOKENS["color-danger"],
    );
    expect(merged["color-alert-info"]).toBe(
      OBSIDIAN_DEFAULT_TOKENS["color-alert-info"],
    );
    expect(merged["font-ui"]).toBe(OBSIDIAN_DEFAULT_TOKENS["font-ui"]);
  });

  it("strips retired derived tokens from merge results", () => {
    const merged = mergeThemeTokens({
      "color-bg": "#000",
      "color-danger-bg": "#2a1518",
      "color-alert-error": "#e06c75",
      "color-surface": "#1a1a1e",
      "color-accent-text": "#ffffff",
      "color-interactive": "#7b8cde",
    });
    expect(merged["color-danger-bg"]).toBeUndefined();
    expect(merged["color-alert-error"]).toBeUndefined();
    expect(merged["color-surface"]).toBeUndefined();
    expect(merged["color-accent-text"]).toBeUndefined();
    expect(merged["color-interactive"]).toBeUndefined();
    expect(merged["color-bg"]).toBe("#000");
  });

  it("stripDerivedThemeTokens removes retired keys only", () => {
    const stripped = stripDerivedThemeTokens({
      "color-bg": "#111",
      "color-text-muted": "#6a6a7a",
      "color-border": "#222",
    });
    expect(stripped).toEqual({ "color-bg": "#111" });
  });

  it("applyTheme writes authorable tokens and every derived colour from Rust", async () => {
    const root = document.documentElement;
    root.style.setProperty("--color-alert-error", "#e06c75");
    root.style.setProperty("--color-interactive", "#7b8cde");

    const theme = makeTheme("core.test", "Test");
    // A theme.json that still carries a retired derived token cannot win.
    theme.tokens["color-surface"] = "#ff0000";
    const tokens = resolveThemeTokens(theme);
    await loadThemePalettes([tokens]);
    applyTheme(theme);

    expect(root.style.getPropertyValue("--color-accent")).toBe(
      tokens["color-accent"],
    );
    expect(root.style.getPropertyValue("--font-ui")).toBe(
      resolveFontStack(theme.tokens["font-ui"]),
    );
    const expected = specCase("spiral.sprig-dark").expect;
    for (const key of DERIVED_THEME_COLOR_KEYS) {
      expect(root.style.getPropertyValue(`--${key}`)).toBe(
        expected.colors[key],
      );
    }
    expect(root.style.getPropertyValue("--color-alert-error")).toBe("");
    expect(root.style.getPropertyValue("--color-interactive")).toBe("");
    expect(root.dataset.appearance).toBe("dark");
  });

  it("takes light/dark from the palette", async () => {
    const theme = themeLike("spiral.sprig");
    await loadThemePalettes([resolveThemeTokens(theme)]);
    applyTheme(theme);
    expect(document.documentElement.dataset.appearance).toBe("light");
  });

  it("derives an uncached theme on demand, keeping the old colours until then", async () => {
    const root = document.documentElement;
    const dark = themeLike("spiral.obsidian");
    await loadThemePalettes([resolveThemeTokens(dark)]);
    applyTheme(dark);

    const light = themeLike("spiral.parchment");
    applyTheme(light);
    expect(root.style.getPropertyValue("--color-surface")).toBe(
      specCase("spiral.obsidian").expect.colors["color-surface"],
    );
    await vi.waitFor(() =>
      expect(root.style.getPropertyValue("--color-surface")).toBe(
        specCase("spiral.parchment").expect.colors["color-surface"],
      ),
    );
    expect(root.dataset.appearance).toBe("light");
  });

  it("ignores a palette that arrives after another theme was applied", async () => {
    const root = document.documentElement;
    let answer: (value: (ThemePalette | null)[]) => void = () => {};
    deriveThemePalettes.mockImplementationOnce(
      () => new Promise((resolve) => (answer = resolve)),
    );
    applyTheme(themeLike("spiral.parchment"));

    const noir = themeLike("spiral.noir");
    await loadThemePalettes([resolveThemeTokens(noir)]);
    applyTheme(noir);
    answer([specCase("spiral.parchment").expect]);
    await Promise.resolve();
    await Promise.resolve();

    expect(root.style.getPropertyValue("--color-surface")).toBe(
      specCase("spiral.noir").expect.colors["color-surface"],
    );
  });

  it("asks Rust once for every theme a window lists", async () => {
    const themes = ["spiral.sprig", "spiral.noir", "spiral.grove"].map((name) =>
      resolveThemeTokens(themeLike(name)),
    );
    await loadThemePalettes(themes);
    await loadThemePalettes(themes);
    expect(deriveThemePalettes).toHaveBeenCalledTimes(1);
    expect(deriveThemePalettes.mock.calls[0]![0]).toHaveLength(3);
  });

  it("applyTheme with transition toggles theme-transition on html", () => {
    const theme = makeTheme("core.test", "Test");
    applyTheme(theme, { transition: true });
    expect(
      document.documentElement.classList.contains("theme-transition"),
    ).toBe(true);
    applyTheme(theme, { transition: false });
    expect(
      document.documentElement.classList.contains("theme-transition"),
    ).toBe(false);
  });

  it("fades every derived colour during a theme switch", () => {
    applyTheme(makeTheme("core.test", "Test"));
    const style = document.getElementById("spiral-theme-transition")!;
    for (const key of DERIVED_THEME_COLOR_KEYS) {
      expect(style.textContent).toContain(`--${key} 200ms`);
    }
  });
});

describe("theme.css derived fallbacks", () => {
  const css = readFileSync(join(process.cwd(), "src/styles/theme.css"), "utf8");

  it("are Obsidian's palette as Rust derives it", () => {
    const obsidian = specCase("spiral.obsidian").expect.colors;
    for (const key of DERIVED_THEME_COLOR_KEYS) {
      expect(css).toContain(`--${key}: ${obsidian[key]};`);
    }
  });

  it("no longer mix theme colours in CSS", () => {
    expect(css).not.toContain("color-mix");
  });

  it.each([
    "src/components/layout/SidebarChrome.css",
    "src/components/ConnectDeviceDialog/HostQrCode.css",
    "src/components/PlaylistEditorModal/PlaylistIconPicker.css",
  ])("are what %s paints with, not its own mixes", (path) => {
    expect(readFileSync(join(process.cwd(), path), "utf8")).not.toContain(
      "color-mix",
    );
  });

  it("cover exactly the colours Rust derives", () => {
    expect([...DERIVED_THEME_COLOR_KEYS].sort()).toEqual(
      Object.keys(specCase("spiral.obsidian").expect.colors).sort(),
    );
  });
});
