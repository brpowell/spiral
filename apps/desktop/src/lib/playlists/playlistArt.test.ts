import { describe, expect, it } from "vitest";
import { testGroups } from "@/test/libraryGroups";
import type { Track } from "@/types/track";
import { DEFAULT_LIBRARY_ICON_ID, resolveIconId } from "@/lib/iconLibrary";
import {
  resolvePlaylistDesignFields,
  uniqueAlbumArtPaths,
} from "./playlistArt";
import {
  defaultPlaylistDesignCover,
  playlistDesignBackgroundStyle,
  randomPlaylistCoverColors,
} from "./playlistCoverPresets";

function track(overrides: Partial<Track> & Pick<Track, "id">): Track {
  return {
    id: overrides.id,
    title: overrides.title ?? "Song",
    artist: overrides.artist ?? null,
    album: overrides.album ?? "Album",
    albumArtist: overrides.albumArtist ?? null,
    trackNumber: overrides.trackNumber ?? null,
    totalTracks: null,
    discNumber: overrides.discNumber ?? null,
    totalDiscs: null,
    year: overrides.year ?? null,
    genre: overrides.genre ?? null,
    durationSeconds: overrides.durationSeconds ?? 180,
    sampleRate: overrides.sampleRate ?? null,
    bitrate: overrides.bitrate ?? null,
    codec: overrides.codec ?? null,
    artPath: overrides.artPath ?? null,
    filePath: overrides.filePath ?? `/music/${overrides.id}.mp3`,
    dateAdded: overrides.dateAdded ?? "2024-01-01",
    playCount: overrides.playCount ?? 0,
    lastPlayedAt: overrides.lastPlayedAt ?? null,
    rating: overrides.rating ?? 0,
  };
}

/** Library groups with the given album membership (keys as Rust would give them). */
function groups(albums: Record<string, Track[]>) {
  return testGroups({
    albums: Object.entries(albums).map(([key, tracks]) => ({
      key,
      title: key,
      tracks,
    })),
  });
}

describe("uniqueAlbumArtPaths", () => {
  it("uses a single tile when multiple tracks share an album but different art paths", () => {
    const tracks = [
      track({ id: "1", artPath: "/cache/art-a.png" }),
      track({ id: "2", artPath: "/cache/art-b.png" }),
    ];
    expect(
      uniqueAlbumArtPaths(tracks, groups({ "OK Computer": tracks })),
    ).toEqual(["/cache/art-a.png"]);
  });

  it("keeps playlist order across distinct albums", () => {
    const a = [
      track({ id: "1", artPath: "/cache/a.png" }),
      track({ id: "2", artPath: "/cache/a2.png" }),
    ];
    const b = [track({ id: "3", artPath: "/cache/b.png" })];
    expect(uniqueAlbumArtPaths([...a, ...b], groups({ A: a, B: b }))).toEqual([
      "/cache/a.png",
      "/cache/b.png",
    ]);
  });

  it("skips tracks without art and still picks later art from that album", () => {
    const tracks = [
      track({ id: "1", artPath: null }),
      track({ id: "2", artPath: "/cache/a.png" }),
    ];
    expect(uniqueAlbumArtPaths(tracks, groups({ A: tracks }))).toEqual([
      "/cache/a.png",
    ]);
  });

  it("limits to four unique albums", () => {
    const tracks = ["a", "b", "c", "d", "e"].map((name, i) =>
      track({ id: String(i), artPath: `/${name}.png` }),
    );
    const albums = Object.fromEntries(tracks.map((t) => [t.id, [t]]));
    expect(uniqueAlbumArtPaths(tracks, groups(albums))).toEqual([
      "/a.png",
      "/b.png",
      "/c.png",
      "/d.png",
    ]);
  });

  it("counts tracks the grouping lacks as their own albums", () => {
    const tracks = [
      track({ id: "1", artPath: "/a.png" }),
      track({ id: "2", artPath: "/b.png" }),
    ];
    expect(uniqueAlbumArtPaths(tracks, groups({}))).toEqual([
      "/a.png",
      "/b.png",
    ]);
  });
});

describe("playlist design covers", () => {
  it("randomizes a solid color without adding a second stop", () => {
    const colors = randomPlaylistCoverColors(false);
    expect(colors.coverBackground).toMatch(/^#[0-9a-f]{6}$/);
    expect(colors.coverBackgroundEnd).toBeNull();
  });

  it("randomizes both stops when a gradient is already set", () => {
    const colors = randomPlaylistCoverColors(true);
    expect(colors.coverBackground).toMatch(/^#[0-9a-f]{6}$/);
    expect(colors.coverBackgroundEnd).toMatch(/^#[0-9a-f]{6}$/);
  });

  it("builds a solid background style", () => {
    expect(playlistDesignBackgroundStyle("#4f46e5", null)).toEqual({
      background: "#4f46e5",
    });
  });

  it("builds a 135deg gradient when an end color is set", () => {
    expect(playlistDesignBackgroundStyle("#f97316", "#db2777")).toEqual({
      background: "linear-gradient(135deg, #f97316, #db2777)",
    });
  });

  it("falls back to the default solid when the start color is empty", () => {
    const defaults = defaultPlaylistDesignCover();
    expect(playlistDesignBackgroundStyle("  ", null)).toEqual({
      background: defaults.coverBackground,
    });
  });

  it("fills design defaults when mode is design", () => {
    expect(resolvePlaylistDesignFields("design", null, null, null)).toEqual(
      defaultPlaylistDesignCover(),
    );
  });

  it("preserves design fields for non-design modes", () => {
    expect(
      resolvePlaylistDesignFields("generated", "#111111", "#222222", "heart"),
    ).toEqual({
      coverBackground: "#111111",
      coverBackgroundEnd: "#222222",
      coverIcon: "heart",
    });
  });

  it("resolves cover icons through the shared library", () => {
    expect(resolveIconId("not-a-real-icon")).toBe(DEFAULT_LIBRARY_ICON_ID);
    expect(resolveIconId("headphones")).toBe("headphones");
    expect(defaultPlaylistDesignCover().coverIcon).toBe(
      DEFAULT_LIBRARY_ICON_ID,
    );
  });
});
