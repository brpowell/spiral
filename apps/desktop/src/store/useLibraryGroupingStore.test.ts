import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { LibraryGroupingPayload } from "@/types/grouping";
import type { Track } from "@/types/track";

const getLibraryGrouping = vi.fn<() => Promise<LibraryGroupingPayload>>();
vi.mock("@/lib/tauri", () => ({
  getLibraryGrouping: () => getLibraryGrouping(),
}));

const { groupingInputsChanged, useLibraryGroupingStore } =
  await import("./useLibraryGroupingStore");

function track(id: string, overrides: Partial<Track> = {}): Track {
  return { id, title: id, album: "A", artPath: null, ...overrides } as Track;
}

function payload(albumTitle: string, ids: string[]): LibraryGroupingPayload {
  return {
    rulesVersion: 1,
    trackIds: ids,
    albums: [
      {
        key: `${albumTitle}\0X`,
        title: albumTitle,
        artist: "X",
        artistKey: "X",
        year: null,
        artTrack: null,
        tracks: ids.map((_, i) => i),
      },
    ],
    discography: [],
    performers: [],
    trackAlbums: ids.map(() => 0),
    trackPerformers: ids.map(() => []),
  };
}

describe("groupingInputsChanged", () => {
  it("ignores fields grouping doesn't read", () => {
    const before = [track("1")];
    expect(
      groupingInputsChanged(before, [{ ...before[0], playCount: 3 }]),
    ).toBe(false);
    expect(groupingInputsChanged(before, [{ ...before[0], album: "B" }])).toBe(
      true,
    );
    expect(
      groupingInputsChanged(before, [{ ...before[0], artPath: "/a" }]),
    ).toBe(true);
    expect(groupingInputsChanged(before, [...before, track("2")])).toBe(true);
  });
});

describe("useLibraryGroupingStore", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    getLibraryGrouping.mockReset();
    useLibraryGroupingStore.setState({ payload: null, library: [] });
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  it("re-joins at once and re-groups after a tag change", async () => {
    getLibraryGrouping.mockResolvedValue(payload("A", ["1"]));
    const store = useLibraryGroupingStore.getState();
    store.setLibrary([track("1")]);
    expect(useLibraryGroupingStore.getState().settled).toBe(false);
    await vi.runAllTimersAsync();
    const state = useLibraryGroupingStore.getState();
    expect(getLibraryGrouping).toHaveBeenCalledTimes(1);
    expect(state.settled).toBe(true);
    expect(state.groups.albums[0].tracks.map((t) => t.id)).toEqual(["1"]);

    // A play count is not a grouping input: re-joined, not re-grouped.
    const played = { ...track("1"), playCount: 5 };
    state.setLibrary([played]);
    await vi.runAllTimersAsync();
    expect(getLibraryGrouping).toHaveBeenCalledTimes(1);
    expect(useLibraryGroupingStore.getState().groups.albums[0].tracks[0]).toBe(
      played,
    );
  });

  it("keeps only the newest grouping when answers arrive out of order", async () => {
    let resolveOld: (p: LibraryGroupingPayload) => void = () => {};
    getLibraryGrouping
      .mockImplementationOnce(() => new Promise((r) => (resolveOld = r)))
      .mockResolvedValueOnce(payload("New", ["1"]));
    useLibraryGroupingStore.setState({ library: [track("1")] });
    const store = useLibraryGroupingStore.getState();
    const old = store.refresh();
    await store.refresh();
    resolveOld(payload("Old", ["1"]));
    await old;
    expect(useLibraryGroupingStore.getState().groups.albums[0].title).toBe(
      "New",
    );
  });
});
