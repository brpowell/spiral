import { describe, expect, it } from "vitest";
import {
  PREFERENCES_SECTIONS,
  visiblePreferencesSections,
} from "./preferencesSections";

describe("PREFERENCES_SECTIONS", () => {
  it("has no Sources section: music folders live under Library", () => {
    const ids = PREFERENCES_SECTIONS.map((section) => section.id);
    expect(ids[0]).toBe("library");
    expect(ids).not.toContain("sources");
  });
});

describe("visiblePreferencesSections", () => {
  it("lists Devices only when the build ships it", () => {
    const ids = (available: boolean) =>
      visiblePreferencesSections(available).map((section) => section.id);
    expect(ids(true)).toContain("devices");
    expect(ids(false)).not.toContain("devices");
    expect(ids(false)).toEqual(ids(true).filter((id) => id !== "devices"));
  });
});
