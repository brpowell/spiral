import {
  applyTheme,
  DEFAULT_THEME_ID,
  findThemeById,
  resolveActiveThemeId,
  resolveThemeTokens,
} from "./theme";
import { loadThemePalettes } from "./themePalette";
import {
  getActiveThemeId,
  getBuiltinThemes,
  loadUserThemes,
  saveActiveThemeId,
} from "@/lib/tauri";
import { useThemeStore } from "@/store/useThemeStore";
import type { Theme } from "@/types/theme";

export async function bootstrapTheme(): Promise<void> {
  let builtin: Theme[] = [];
  let user: Theme[] = [];
  let activeThemeId = DEFAULT_THEME_ID;

  try {
    [builtin, user, activeThemeId] = await Promise.all([
      getBuiltinThemes(),
      loadUserThemes(),
      getActiveThemeId(),
    ]);
  } catch {
    useThemeStore.getState().initializeFromBootstrap([], DEFAULT_THEME_ID);
    return;
  }

  const themes: Theme[] = [...builtin, ...user];
  const resolvedId = resolveActiveThemeId(themes, activeThemeId);
  const theme = findThemeById(themes, resolvedId);

  // Derive every listed theme's colours up front: applying the active one and
  // drawing theme cards then needs no further round trip.
  await loadThemePalettes(themes.map(resolveThemeTokens));

  if (theme) {
    applyTheme(theme);
  }

  if (resolvedId !== activeThemeId) {
    try {
      await saveActiveThemeId(resolvedId);
    } catch {
      // Settings write failed; in-memory state is still corrected.
    }
  }

  useThemeStore.getState().initializeFromBootstrap(themes, resolvedId);
}
