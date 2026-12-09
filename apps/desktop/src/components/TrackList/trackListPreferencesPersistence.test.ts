import { beforeEach, describe, expect, it, vi } from "vitest";

const getPrefs = vi.fn();
const savePrefs = vi.fn();

vi.mock("@/lib/tauri", () => ({
  getTrackListPreferences: (...args: unknown[]) => getPrefs(...args),
  saveTrackListPreferences: (...args: unknown[]) => savePrefs(...args),
}));

describe("track list preferences persistence", () => {
  beforeEach(() => {
    vi.resetModules();
    getPrefs.mockReset();
    savePrefs.mockReset();
  });

  it("keeps the source column hidden across loads", async () => {
    getPrefs.mockResolvedValue({
      columnWidths: {},
      hiddenColumnsByPreset: { library: ["year", "source"] },
      columnOrderByPreset: {},
    });
    const { loadTrackListPreferences, hiddenColumnIdsForPreset } =
      await import("./trackListPreferences");
    const prefs = await loadTrackListPreferences();
    expect(hiddenColumnIdsForPreset("library", prefs)).toContain("source");
  });

  it("keeps a saved source width and position", async () => {
    getPrefs.mockResolvedValue({
      columnWidths: { source: 200 },
      hiddenColumnsByPreset: {},
      columnOrderByPreset: { library: ["index", "source", "title"] },
    });
    const { loadTrackListPreferences } = await import("./trackListPreferences");
    const prefs = await loadTrackListPreferences();
    expect(prefs.columnWidths.source).toBe(200);
    expect(prefs.columnOrderByPreset.library).toContain("source");
  });

  it("hides the size column in lists saved before it, once", async () => {
    getPrefs.mockResolvedValue({
      columnWidths: {},
      hiddenColumnsByPreset: { library: ["year"], device: ["year"] },
      columnOrderByPreset: {},
    });
    const { loadTrackListPreferences, hiddenColumnIdsForPreset } =
      await import("./trackListPreferences");
    const prefs = await loadTrackListPreferences();
    expect(hiddenColumnIdsForPreset("library", prefs)).toEqual([
      "year",
      "size",
    ]);
    // Shown by default on a device's page.
    expect(hiddenColumnIdsForPreset("device", prefs)).toEqual(["year"]);
    expect(prefs.seenColumns).toContain("size");
  });

  it("keeps the size column shown once the user shows it", async () => {
    getPrefs.mockResolvedValue({
      columnWidths: {},
      hiddenColumnsByPreset: { library: ["year"] },
      columnOrderByPreset: {},
      seenColumns: ["size"],
    });
    const { loadTrackListPreferences, hiddenColumnIdsForPreset } =
      await import("./trackListPreferences");
    const prefs = await loadTrackListPreferences();
    expect(hiddenColumnIdsForPreset("library", prefs)).toEqual(["year"]);
  });
});
