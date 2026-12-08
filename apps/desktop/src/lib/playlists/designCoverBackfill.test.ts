import { beforeEach, describe, expect, it, vi } from "vitest";
import type { DesignCoverJob } from "@/lib/tauri";
import type { PlaylistId } from "@/types/playlist";

const api = vi.hoisted(() => ({
  getPlaylistsMissingDesignCover: vi.fn(),
  storePlaylistDesignCover: vi.fn(),
  renderDesignCover: vi.fn(),
}));

vi.mock("@/lib/tauri", () => ({
  getPlaylistsMissingDesignCover: api.getPlaylistsMissingDesignCover,
  storePlaylistDesignCover: api.storePlaylistDesignCover,
}));
vi.mock("./designCoverImage", () => ({
  DESIGN_COVER_RENDER_VERSION: 7,
  renderDesignCover: api.renderDesignCover,
}));

import { usePlaylistStore } from "@/store/usePlaylistStore";
import { backfillDesignCovers } from "./designCoverBackfill";

function design(id: string, background: string): DesignCoverJob {
  return {
    id: id as PlaylistId,
    coverBackground: background,
    coverBackgroundEnd: null,
    coverIcon: "note",
  };
}

const rendered = (background: string | null) => ({
  pngBase64: `png:${background}`,
  renderVersion: 7,
});

describe("backfillDesignCovers", () => {
  beforeEach(() => {
    vi.resetAllMocks();
    vi.spyOn(console, "warn").mockImplementation(() => {});
    api.renderDesignCover.mockImplementation(async (f: DesignCoverJob) =>
      rendered(f.coverBackground),
    );
    api.storePlaylistDesignCover.mockResolvedValue(true);
    usePlaylistStore.setState({ editingPlaylistId: null });
  });

  it("leaves the playlist open in the editor for its save", async () => {
    api.getPlaylistsMissingDesignCover.mockResolvedValue([
      design("a", "#111111"),
      design("b", "#222222"),
    ]);
    usePlaylistStore.setState({ editingPlaylistId: "b" as PlaylistId });
    expect(await backfillDesignCovers()).toBe(1);
    expect(api.storePlaylistDesignCover.mock.calls.map(([id]) => id)).toEqual([
      "a",
    ]);
  });

  it("renders and stores each design the host lists as missing", async () => {
    api.getPlaylistsMissingDesignCover.mockResolvedValue([
      design("a", "#111111"),
      design("b", "#222222"),
    ]);
    expect(await backfillDesignCovers()).toBe(2);
    expect(api.getPlaylistsMissingDesignCover).toHaveBeenCalledWith(7);
    expect(api.storePlaylistDesignCover.mock.calls).toEqual([
      [
        "a",
        {
          coverBackground: "#111111",
          coverBackgroundEnd: null,
          coverIcon: "note",
        },
        rendered("#111111"),
      ],
      [
        "b",
        {
          coverBackground: "#222222",
          coverBackgroundEnd: null,
          coverIcon: "note",
        },
        rendered("#222222"),
      ],
    ]);
  });

  it("does nothing when every design has its cover", async () => {
    api.getPlaylistsMissingDesignCover.mockResolvedValue([]);
    expect(await backfillDesignCovers()).toBe(0);
    expect(api.renderDesignCover).not.toHaveBeenCalled();
  });

  it("goes on past a failed render and skips a design edited meanwhile", async () => {
    api.getPlaylistsMissingDesignCover.mockResolvedValue([
      design("a", "#111111"),
      design("b", "#222222"),
      design("c", "#333333"),
    ]);
    api.renderDesignCover.mockImplementation(async (f: DesignCoverJob) => {
      if (f.coverBackground === "#111111") throw new Error("decode failed");
      return rendered(f.coverBackground);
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
