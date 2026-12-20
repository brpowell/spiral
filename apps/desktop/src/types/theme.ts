import type { PackZone } from "./pack";

/** Token map may be incomplete on incomplete drafts; use `resolveThemeTokens` before apply/preview. */
export interface ThemeTokens {
  "color-bg"?: string;
  "color-text-primary"?: string;
  "color-accent"?: string;
  "color-danger"?: string;
  "color-alert-info"?: string;
  "color-alert-success"?: string;
  "color-alert-warning"?: string;
  /** A font id from `lib/fonts.ts`, not a CSS stack. */
  "font-ui"?: string;
  [key: string]: string | undefined;
}

export interface Theme {
  /** Effective id: `publisherId.theme.id`. */
  id: string;
  /** Human-readable display label. */
  name: string;
  /** Freeform credit for the contribution's creator. */
  author: string;
  description: string;
  tokens: ThemeTokens;
  /** Structured maintainer/distributor slug. */
  publisherId: string;
  /** Semver content version of this item build. */
  version: string;
  zone: PackZone;
  /** Authoring drafts (linked). */
  mutable: boolean;
}

/** Required token keys for applying a theme (theme-v1 schema). */
export const REQUIRED_THEME_TOKEN_KEYS = [
  "color-bg",
  "color-text-primary",
  "color-accent",
  "color-danger",
  "font-ui",
] as const;

/** Every colour derived from a theme's authored tokens (`derive_theme_palettes`). */
export interface ThemePalette {
  appearance: "light" | "dark";
  /** Colours by CSS custom property name without `--`: `DERIVED_THEME_COLOR_KEYS`. */
  colors: Record<string, string>;
}

/**
 * Colours the desktop sets from a `ThemePalette`, as CSS custom properties.
 * Mirrors `Palette::derived` in `libs/appearance`.
 */
export const DERIVED_THEME_COLOR_KEYS = [
  "color-surface",
  "color-surface-raised",
  "color-border",
  "color-chrome",
  "color-rail-end",
  "color-raised-sheen",
  "color-text-secondary",
  "color-text-muted",
  "color-text-muted-on-raised",
  "color-accent-muted",
  "color-accent-text",
  "color-interactive-selected-text",
  "color-interactive-hover",
  "color-interactive-selected",
  "color-control",
  "color-control-border",
  "color-control-hover",
  "color-control-border-hover",
  "color-danger-bg",
  "color-danger-border",
  "color-alert-info-bg",
  "color-alert-info-border",
  "color-alert-success-bg",
  "color-alert-success-border",
  "color-alert-warning-bg",
  "color-alert-warning-border",
  "scrollbar-thumb-bg",
  "scrollbar-thumb-hover-bg",
  "color-text-label",
  "color-interactive-selected-strong",
  "color-interactive-selected-strong-hover",
  "color-qr-module",
  "color-qr-module-end",
  "color-qr-card",
  "color-qr-card-top",
  "color-qr-card-bottom",
  "color-qr-edge",
  "color-qr-lift",
] as const;

/**
 * Formerly authorable tokens now derived by `libs/appearance`. Stripped on merge/apply so
 * older theme.json values cannot override the washes.
 */
export const DERIVED_THEME_TOKEN_KEYS = [
  "color-surface",
  "color-surface-raised",
  "color-border",
  "color-text-secondary",
  "color-text-muted",
  "color-text-muted-on-raised",
  "color-accent-muted",
  "color-accent-text",
  "color-interactive",
  "color-interactive-selected-text",
  "color-danger-bg",
  "color-alert-error",
  "color-alert-error-bg",
  "color-alert-error-border",
  "color-alert-info-bg",
  "color-alert-info-border",
  "color-alert-success-bg",
  "color-alert-success-border",
  "color-alert-warning-bg",
  "color-alert-warning-border",
] as const;
