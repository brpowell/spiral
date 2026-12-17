import { renderHook, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { usePlayerStore } from "@/store/usePlayerStore";
import type { Track } from "@/types/track";

const artPaletteSwatches = vi.hoisted(() => vi.fn());
vi.mock("@/lib/tauri", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/tauri")>()),
  artPaletteSwatches,
}));

import { getDefaultPalette } from "@/lib/ui/palette";
import { useThemeAccent } from "@/hooks/useThemeAccent";
import { useVisualizerPalette } from "./context";

function track(id: string, artPath: string | null): Track {
  return {
    id,
    title: "Song",
    artist: "Artist",
    album: "Album",
    albumArtist: "Artist",
    trackNumber: 1,
    totalTracks: null,
    discNumber: 1,
    totalDiscs: null,
    year: null,
    genre: null,
    durationSeconds: 180,
    sampleRate: null,
    bitrate: null,
    codec: null,
    filePath: `/library/${id}.mp3`,
    artPath,
    dateAdded: "2024-01-01",
    playCount: 0,
    lastPlayedAt: null,
    rating: 128,
  } as Track;
}

function play(t: Track) {
  usePlayerStore.setState({
    library: [t],
    playbackTracks: [],
    currentTrackId: t.id,
  } as never);
}

afterEach(() => {
  artPaletteSwatches.mockReset();
  usePlayerStore.setState({
    library: [],
    playbackTracks: [],
    currentTrackId: null,
  } as never);
});

describe("useVisualizerPalette", () => {
  it("gives the cover's swatches from the backend", async () => {
    artPaletteSwatches.mockResolvedValue(["#cc1c2c", "#f4dc3c"]);
    play(track("t1", "/art/one.jpg"));
    const { result } = renderHook(() => useVisualizerPalette());
    await waitFor(() => expect(result.current).toEqual(["#cc1c2c", "#f4dc3c"]));
    expect(artPaletteSwatches).toHaveBeenCalledWith("/art/one.jpg");
  });

  it("uses the theme accent's shades without art, and never asks", () => {
    play(track("t2", null));
    const accent = renderHook(() => useThemeAccent()).result.current;
    const { result } = renderHook(() => useVisualizerPalette());
    expect(result.current).toEqual(getDefaultPalette(accent));
    expect(artPaletteSwatches).not.toHaveBeenCalled();
  });

  it("uses the accent's shades when the cover has no usable colour", async () => {
    vi.spyOn(console, "warn").mockImplementation(() => {});
    artPaletteSwatches.mockRejectedValue(new Error("unreadable"));
    play(track("t3", "/art/broken.jpg"));
    const accent = renderHook(() => useThemeAccent()).result.current;
    const { result } = renderHook(() => useVisualizerPalette());
    await waitFor(() => expect(artPaletteSwatches).toHaveBeenCalled());
    await waitFor(() =>
      expect(result.current).toEqual(getDefaultPalette(accent)),
    );
  });
});
