import { deriveThemePalettes } from "@/lib/tauri";
import type { ThemePalette, ThemeTokens } from "@/types/theme";

/** The tokens a palette is derived from; nothing else changes it. */
const PALETTE_INPUT_KEYS = [
  "color-bg",
  "color-text-primary",
  "color-accent",
  "color-danger",
  "color-alert-info",
  "color-alert-success",
  "color-alert-warning",
] as const;

/** Palettes by input tokens. `null` marks tokens the backend could not derive. */
const palettes = new Map<string, ThemePalette | null>();
const pending = new Map<string, Promise<void>>();

function paletteInput(tokens: ThemeTokens): Record<string, string> {
  const input: Record<string, string> = {};
  for (const key of PALETTE_INPUT_KEYS) {
    const value = tokens[key];
    if (value !== undefined) input[key] = value;
  }
  return input;
}

export function paletteKey(tokens: ThemeTokens): string {
  return JSON.stringify(PALETTE_INPUT_KEYS.map((key) => tokens[key] ?? null));
}

/**
 * The palette for these (resolved) tokens if it has been derived: a palette,
 * `null` when the tokens cannot be derived, `undefined` when not loaded yet.
 */
export function cachedThemePalette(
  tokens: ThemeTokens,
): ThemePalette | null | undefined {
  return palettes.get(paletteKey(tokens));
}

/**
 * Derives the palettes not cached yet, in one backend call. Call it with every
 * theme a window may show, so `applyTheme` and previews find them synchronously.
 */
export async function loadThemePalettes(
  tokenSets: ThemeTokens[],
): Promise<void> {
  const waits: Promise<void>[] = [];
  const missing = new Map<string, ThemeTokens>();
  for (const tokens of tokenSets) {
    const key = paletteKey(tokens);
    if (palettes.has(key)) continue;
    const inFlight = pending.get(key);
    if (inFlight) {
      waits.push(inFlight);
    } else {
      missing.set(key, tokens);
    }
  }

  if (missing.size > 0) {
    const keys = [...missing.keys()];
    const request = deriveThemePalettes([...missing.values()].map(paletteInput))
      .then((results) => {
        keys.forEach((key, i) => palettes.set(key, results[i] ?? null));
      })
      .catch((err: unknown) => {
        // Not cached: a later call tries again.
        console.error("Failed to derive theme colours:", err);
      })
      .finally(() => {
        for (const key of keys) pending.delete(key);
      });
    for (const key of keys) pending.set(key, request);
    waits.push(request);
  }

  await Promise.all(waits);
}

/** The palette for these (resolved) tokens, derived if needed. */
export async function themePalette(
  tokens: ThemeTokens,
): Promise<ThemePalette | null> {
  const cached = cachedThemePalette(tokens);
  if (cached !== undefined) return cached;
  await loadThemePalettes([tokens]);
  return cachedThemePalette(tokens) ?? null;
}

/** Palette colours as CSS custom properties (`--color-surface`, …). */
export function paletteStyle(
  palette: ThemePalette | null | undefined,
): Record<string, string> {
  if (!palette) return {};
  return Object.fromEntries(
    Object.entries(palette.colors).map(([key, value]) => [`--${key}`, value]),
  );
}

/** Test hook: forget every palette. */
export function clearThemePalettes(): void {
  palettes.clear();
  pending.clear();
}
