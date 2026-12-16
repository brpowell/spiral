import type { CSSProperties } from "react";
import { resolveThemeTokens } from "@/lib/theme/theme";
import { paletteStyle } from "@/lib/theme/themePalette";
import { useThemePalette } from "@/hooks/useThemePalette";
import type { Theme } from "@/types/theme";
import "./ThemesSection.css";

/** Background / surface / accent bands for a theme's tokens. */
export function ThemeSwatchPreview({
  theme,
}: {
  theme: Pick<Theme, "tokens">;
}) {
  const tokens = resolveThemeTokens(theme);
  const palette = useThemePalette(tokens);
  const previewVars = {
    ...paletteStyle(palette),
    "--color-bg": tokens["color-bg"],
    "--color-text-primary": tokens["color-text-primary"],
    "--color-accent": tokens["color-accent"],
  } as CSSProperties;

  return (
    <span
      className="theme-picker__preview-vars theme-derived"
      style={previewVars}
    >
      <span className="theme-picker__preview-bg" />
      <span className="theme-picker__preview-surface" />
      <span className="theme-picker__preview-accent" />
    </span>
  );
}
