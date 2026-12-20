import { beforeEach, describe, expect, it, vi } from "vitest";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({
  invoke,
  convertFileSrc: (path: string) => `asset://localhost/${path}`,
}));

import { artPalette, getDefaultPalette } from "./palette";

describe("artPalette", () => {
  beforeEach(() => {
    invoke.mockReset();
    vi.spyOn(console, "warn").mockImplementation(() => {});
  });

  it("asks the backend for the cover's swatches and uses them as they are", async () => {
    invoke.mockResolvedValue(["#cc1c2c", "#f4dc3c", "#145ccc"]);
    await expect(artPalette("/music/a/cover.jpg", "#e0457b")).resolves.toEqual([
      "#cc1c2c",
      "#f4dc3c",
      "#145ccc",
    ]);
    expect(invoke).toHaveBeenCalledWith("art_palette_swatches", {
      artPath: "/music/a/cover.jpg",
    });
  });

  it("falls back to the accent's shades when the cover has no usable colour", async () => {
    invoke.mockResolvedValue([]);
    await expect(artPalette("/music/white.png", "#e0457b")).resolves.toEqual(
      getDefaultPalette("#e0457b"),
    );
  });

  it("falls back to the accent's shades when the backend fails", async () => {
    invoke.mockRejectedValue(new Error("no such command"));
    await expect(artPalette("/music/a.jpg", "#3a7bd5")).resolves.toEqual(
      getDefaultPalette("#3a7bd5"),
    );
    expect(console.warn).toHaveBeenCalled();
  });

  it("falls back to Spiral green without an accent", async () => {
    invoke.mockResolvedValue([]);
    await expect(artPalette("/music/a.jpg")).resolves.toEqual(
      getDefaultPalette(),
    );
  });
});
