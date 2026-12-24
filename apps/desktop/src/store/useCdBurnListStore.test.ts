import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Track } from "@/types/track";

// The unit tests run in Node, which has no localStorage.
const storage = vi.hoisted(() => {
  const data = new Map<string, string>();
  const fake = {
    getItem: (key: string) => data.get(key) ?? null,
    setItem: (key: string, value: string) => void data.set(key, value),
    removeItem: (key: string) => void data.delete(key),
    clear: () => data.clear(),
  };
  (globalThis as { localStorage?: unknown }).localStorage = fake;
  return data;
});

// The toast needs a window to time itself out.
vi.mock("@/lib/cd/cdAddedToast", () => ({ showCdAddedToast: vi.fn() }));

const { CD_BURN_LIST_STORAGE_KEY, useCdBurnListStore } =
  await import("./useCdBurnListStore");

function track(id: string): Track {
  return {
    id,
    title: `Song ${id}`,
    artist: "Artist",
    album: "Album",
    albumArtist: "Band",
    durationSeconds: 60,
    filePath: `/music/${id}.flac`,
  } as Track;
}

function shape() {
  return useCdBurnListStore
    .getState()
    .groups.map((group) => group.tracks.map((t) => t.trackId));
}

beforeEach(() => {
  useCdBurnListStore.getState().clear();
  storage.clear();
});

describe("useCdBurnListStore", () => {
  it("adds albums as groups and loose tracks one group each", () => {
    const { addGroup, addTracks } = useCdBurnListStore.getState();
    addGroup({
      kind: "album",
      title: "Album",
      performer: "Band",
      tracks: [track("1"), track("2")],
    });
    addTracks([track("3"), track("4")]);
    expect(shape()).toEqual([["1", "2"], ["3"], ["4"]]);
  });

  it("splits a group when a track is dragged out, and reorders inside one", () => {
    const store = useCdBurnListStore.getState();
    store.addGroup({
      kind: "playlist",
      title: "Mix",
      performer: null,
      tracks: [track("1"), track("2"), track("3")],
    });
    store.addTracks([track("4")]);
    const [mix, single] = useCdBurnListStore.getState().groups;

    store.moveTrack(mix.tracks[0].entryId, { groupId: mix.id, index: 3 });
    expect(shape()).toEqual([["2", "3", "1"], ["4"]]);

    store.moveTrack(mix.tracks[2].entryId, { groupId: single.id, index: 1 });
    expect(shape()).toEqual([["2"], ["1"], ["4"], ["3"]]);
  });

  it("removes tracks", () => {
    const store = useCdBurnListStore.getState();
    store.addTracks([track("1"), track("2")]);
    store.removeTracks([
      useCdBurnListStore.getState().groups[0].tracks[0].entryId,
    ]);
    expect(shape()).toEqual([["2"]]);
  });

  it("persists the list and its CD-Text, and loads it back", async () => {
    const store = useCdBurnListStore.getState();
    store.addTracks([track("1")]);
    const entryId = useCdBurnListStore.getState().groups[0].tracks[0].entryId;
    store.setTrackCdText(entryId, { cdTextTitle: "On the disc" });
    store.setDiscCdText({ discTitle: "My Mix" });

    const saved = JSON.parse(storage.get(CD_BURN_LIST_STORAGE_KEY)!);
    expect(saved.state.discTitle).toBe("My Mix");
    expect(saved.state.groups[0].tracks[0].cdTextTitle).toBe("On the disc");
    expect(saved.state.addGroup).toBeUndefined();

    // A restart: memory is gone, storage is not.
    const persisted = storage.get(CD_BURN_LIST_STORAGE_KEY)!;
    useCdBurnListStore.setState({
      groups: [],
      discTitle: null,
      discPerformer: null,
    });
    storage.set(CD_BURN_LIST_STORAGE_KEY, persisted);
    await useCdBurnListStore.persist.rehydrate();
    expect(shape()).toEqual([["1"]]);
    expect(useCdBurnListStore.getState().discTitle).toBe("My Mix");
  });
});
