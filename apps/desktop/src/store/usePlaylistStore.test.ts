import { beforeEach, describe, expect, it, vi } from "vitest";
import type { PlaylistId } from "@/types/playlist";

const api = vi.hoisted(() => ({
  createPlaylist: vi.fn(),
  updatePlaylist: vi.fn(),
  getPlaylists: vi.fn(),
  designCoverForSave: vi.fn(),
}));

vi.mock("@/lib/tauri", () => ({
  createPlaylist: api.createPlaylist,
  updatePlaylist: api.updatePlaylist,
  getPlaylists: api.getPlaylists,
  addTracksToPlaylist: vi.fn(),
  removeTracksFromPlaylist: vi.fn(),
  reorderPlaylistTracks: vi.fn(),
  reorderPlaylists: vi.fn(),
  deletePlaylist: vi.fn(),
  touchPlaylist: vi.fn(),
}));
vi.mock("@/lib/art/artDisplayCache", () => ({ refreshArtDisplay: vi.fn() }));
vi.mock("@/lib/playlists/designCoverImage", () => ({
  designCoverForSave: api.designCoverForSave,
}));

import { usePlaylistStore } from "./usePlaylistStore";

const render = { pngBase64: "cG5n", renderVersion: 1 };

const design = {
  imageMode: "design" as const,
  customImagePath: null,
  coverBackground: "#ff0000",
  coverBackgroundEnd: "#0000ff",
  coverIcon: "note",
};

describe("usePlaylistStore design covers", () => {
  beforeEach(() => {
    vi.resetAllMocks();
    api.getPlaylists.mockResolvedValue([]);
    api.createPlaylist.mockResolvedValue("p1" as PlaylistId);
    api.designCoverForSave.mockImplementation(async (mode: string) =>
      mode === "design" ? render : null,
    );
  });

  it("sends the design's render with a new playlist", async () => {
    await usePlaylistStore.getState().createPlaylist("Mix", null, design);
    expect(api.designCoverForSave).toHaveBeenCalledWith("design", design);
    expect(api.createPlaylist).toHaveBeenCalledWith(
      "Mix",
      null,
      design,
      render,
    );
  });

  it("re-renders on every save in design mode, and sends none for generated", async () => {
    const id = "p1" as PlaylistId;
    await usePlaylistStore.getState().updatePlaylist(id, "Mix", null, design);
    expect(api.updatePlaylist).toHaveBeenLastCalledWith(
      id,
      "Mix",
      null,
      design,
      render,
    );
    const generated = { ...design, imageMode: "generated" as const };
    await usePlaylistStore
      .getState()
      .updatePlaylist(id, "Mix", null, generated);
    expect(api.updatePlaylist).toHaveBeenLastCalledWith(
      id,
      "Mix",
      null,
      generated,
      null,
    );
  });
});
