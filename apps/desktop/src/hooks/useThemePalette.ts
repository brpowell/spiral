import { useEffect, useState } from "react";
import {
  cachedThemePalette,
  paletteKey,
  themePalette,
} from "@/lib/theme/themePalette";
import type { ThemePalette, ThemeTokens } from "@/types/theme";

/**
 * The derived colours for resolved theme tokens. Synchronous when the palette
 * is cached (every listed theme is); otherwise derived in the background,
 * keeping the previous palette until it arrives so a preview never flashes.
 */
export function useThemePalette(tokens: ThemeTokens): ThemePalette | null {
  const key = paletteKey(tokens);
  const cached = cachedThemePalette(tokens);
  const [loaded, setLoaded] = useState<ThemePalette | null>(cached ?? null);

  useEffect(() => {
    if (cachedThemePalette(tokens) !== undefined) return;
    let current = true;
    void themePalette(tokens).then((palette) => {
      if (current && palette) setLoaded(palette);
    });
    return () => {
      current = false;
    };
    // `key` stands for the tokens that matter.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key]);

  return cached ?? loaded;
}
