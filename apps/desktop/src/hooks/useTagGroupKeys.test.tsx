import { renderHook, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { getGroupingKeys } from "@/lib/tauri";
import type { Track } from "@/types/track";
import { useTagGroupKeys } from "./useTagGroupKeys";

vi.mock("@/lib/tauri", () => ({
  getGroupingKeys: vi.fn(),
}));

function cdTrack(id: string): Track {
  return {
    id,
    title: "Song",
    artist: "Band",
    album: "Record",
    albumArtist: null,
  } as Track;
}

describe("useTagGroupKeys", () => {
  it("re-keys the same tags under another drive's track ids", async () => {
    vi.mocked(getGroupingKeys).mockResolvedValue([
      {
        albumKey: "Record\0Band",
        albumTitle: "Record",
        albumArtistKey: "Band",
        albumArtist: "Band",
        performers: [{ key: "Band", name: "Band" }],
      },
    ]);
    const { result, rerender } = renderHook(
      ({ tracks }) => useTagGroupKeys(tracks),
      { initialProps: { tracks: [cdTrack("cd:A:1")] } },
    );
    await waitFor(() => expect(result.current.has("cd:A:1")).toBe(true));

    rerender({ tracks: [cdTrack("cd:B:1")] });
    await waitFor(() => expect(result.current.has("cd:B:1")).toBe(true));
    expect(result.current.has("cd:A:1")).toBe(false);
  });
});
