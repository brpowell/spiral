import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Playlist, PlaylistId } from "@/types/playlist";

const api = vi.hoisted(() => ({
  getPlaylistsMissingDesignCover: vi.fn(),
  storePlaylistDesignCover: vi.fn(),
  renderDesignCoverPng: vi.fn(),
}));

vi.mock("@/lib/tauri", () => ({
  getPlaylistsMissingDesignCover: api.getPlaylistsMissingDesignCover,
  storePlaylistDesignCover: api.storePlaylistDesignCover,
}));
vi.mock("./designCoverImage", () => ({
  renderDesignCoverPng: api.renderDesignCoverPng,
}));

import { backfillDesignCovers } from "./designCoverBackfill";

function design(id: string, background: string): Playlist {
  return {
    id: id as PlaylistId,
    title: id,
    description: null,
    dateCreated: "",
    lastUsedAt: "",
    trackIds: [],
    imageMode: "design",
    customImagePath: null,
    coverBackground: background,
    coverBackgroundEnd: null,
    coverIcon: "note",
  };
}

describe("backfillDesignCovers", () => {
  beforeEach(() => {
    vi.resetAllMocks();
    vi.spyOn(console, "warn").mockImplementation(() => {});
    api.renderDesignCoverPng.mockImplementation(
      async (f: Playlist) => `png:${f.coverBackground}`,
    );
    api.storePlaylistDesignCover.mockResolvedValue(true);
  });

  it("renders and stores each design the host lists as missing", async () => {
    api.getPlaylistsMissingDesignCover.mockResolvedValue([
      design("a", "#111111"),
      design("b", "#222222"),
    ]);
    expect(await backfillDesignCovers()).toBe(2);
    expect(api.storePlaylistDesignCover.mock.calls).toEqual([
      [
        "a",
        {
          coverBackground: "#111111",
          coverBackgroundEnd: null,
          coverIcon: "note",
        },
        "png:#111111",
      ],
      [
        "b",
        {
          coverBackground: "#222222",
          coverBackgroundEnd: null,
          coverIcon: "note",
        },
        "png:#222222",
      ],
    ]);
  });

  it("does nothing when every design has its cover", async () => {
    api.getPlaylistsMissingDesignCover.mockResolvedValue([]);
    expect(await backfillDesignCovers()).toBe(0);
    expect(api.renderDesignCoverPng).not.toHaveBeenCalled();
  });

  it("goes on past a failed render and skips a design edited meanwhile", async () => {
    api.getPlaylistsMissingDesignCover.mockResolvedValue([
      design("a", "#111111"),
      design("b", "#222222"),
      design("c", "#333333"),
    ]);
    api.renderDesignCoverPng.mockImplementation(async (f: Playlist) => {
      if (f.coverBackground === "#111111") throw new Error("decode failed");
      return "png";
    });
    api.storePlaylistDesignCover.mockImplementation(
      async (id: PlaylistId) => id !== "b",
    );
    expect(await backfillDesignCovers()).toBe(1);
    expect(api.storePlaylistDesignCover).toHaveBeenCalledTimes(2);
  });

  it("stops between playlists when cancelled", async () => {
    api.getPlaylistsMissingDesignCover.mockResolvedValue([
      design("a", "#111111"),
      design("b", "#222222"),
    ]);
    let stop = false;
    api.storePlaylistDesignCover.mockImplementation(async () => {
      stop = true;
      return true;
    });
    expect(await backfillDesignCovers(() => stop)).toBe(1);
  });

  it("shares a run already in progress", async () => {
    api.getPlaylistsMissingDesignCover.mockResolvedValue([design("a", "#1")]);
    const first = backfillDesignCovers();
    const second = backfillDesignCovers();
    expect(second).toBe(first);
    expect(await first).toBe(1);
    expect(api.getPlaylistsMissingDesignCover).toHaveBeenCalledTimes(1);
  });
});
