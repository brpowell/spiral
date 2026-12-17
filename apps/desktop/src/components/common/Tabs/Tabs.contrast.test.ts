// @vitest-environment happy-dom
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

const TABS_CSS = readFileSync(join(__dirname, "Tabs.css"), "utf8");

/** Body of the first rule whose selector matches exactly. */
function ruleBody(selector: string): string {
  const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const match = new RegExp(`(?:^|\\n)${escaped}\\s*\\{([^}]*)\\}`).exec(
    TABS_CSS,
  );
  if (!match) throw new Error(`Rule not found: ${selector}`);
  return match[1]!;
}

describe("tab selected-state colors", () => {
  it.each([
    ".tabs--underline .tabs__tab--selected",
    ".tabs__badge",
    ".tabs__indicator",
  ])("%s uses the selected-text token, not the raw accent", (selector) => {
    const body = ruleBody(selector);
    expect(body).toContain("var(--color-interactive-selected-text)");
    expect(body).not.toMatch(/var\(--color-accent\)/);
  });

  // That the label clears AA on every tab surface is checked where it is
  // derived: `libs/appearance/tests/contrast.rs`.
});
