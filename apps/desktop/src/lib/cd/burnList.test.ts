import { describe, expect, it } from "vitest";
import { burnState } from "@/lib/cd/cdBurnTestState";
import type { Album } from "@/types/album";
import type { Playlist } from "@/types/playlist";
import type { Track } from "@/types/track";
import {
  burnRowProgress,
  albumBurnSource,
  burnDowngrade,
  burnDropTargetFromOrder,
  burnGroupFromSource,
  burnGroupsFromTracks,
  burnLayout,
  burnListFits,
  burnListProblem,
  burnListRows,
  defaultBurnDiscText,
  moveBurnTrack,
  movedBurnEntryId,
  playlistBurnSource,
  removeBurnTrack,
  updateBurnTrack,
  type BurnGroup,
} from "./burnList";

function track(id: string, durationSeconds: number | null = 60): Track {
  return {
    id,
    title: `Song ${id}`,
    artist: `Artist ${id}`,
    album: "Album",
    albumArtist: "Band",
    durationSeconds,
    filePath: `/music/${id}.flac`,
  } as Track;
}

let nextId = 0;
/** Ids unique across the whole file, like the real ones. */
function ids() {
  return () => `id${++nextId}`;
}

/** Group ids and the track ids in each, for readable assertions. */
function shape(groups: BurnGroup[]) {
  return groups.map((group) => group.tracks.map((t) => t.trackId));
}

function album(...trackIds: string[]): BurnGroup {
  return burnGroupFromSource(
    {
      kind: "album",
      title: "Album",
      performer: "Band",
      tracks: trackIds.map((id) => track(id)),
    },
    ids(),
  )!;
}

function entry(groups: BurnGroup[], trackId: string): string {
  for (const group of groups) {
    for (const t of group.tracks) if (t.trackId === trackId) return t.entryId;
  }
  throw new Error(`no ${trackId}`);
}

describe("grouping", () => {
  it("keeps an album or playlist whole, in its own order", () => {
    const group = burnGroupFromSource(
      albumBurnSource({
        key: "k",
        title: "Album",
        titleKnown: true,
        artist: "Band",
        artistKnown: true,
        tracks: [track("3"), track("1"), track("2")],
      } as Album),
      ids(),
    )!;
    expect(group.kind).toBe("album");
    expect(group.tracks.map((t) => t.trackId)).toEqual(["3", "1", "2"]);
    expect(group).toMatchObject({ title: "Album", performer: "Band" });

    const playlist = burnGroupFromSource(
      playlistBurnSource({ title: "Mix" } as Playlist, [track("9")]),
      ids(),
    )!;
    expect(playlist).toMatchObject({
      kind: "playlist",
      title: "Mix",
      performer: null,
    });
  });

  it("leaves out an unknown album title or artist", () => {
    const source = albumBurnSource({
      title: "Unknown Album",
      titleKnown: false,
      artist: "Unknown Artist",
      artistKnown: false,
      tracks: [track("1")],
    } as Album);
    expect(source).toMatchObject({ title: null, performer: null });
  });

  it("makes no group from nothing", () => {
    expect(
      burnGroupFromSource({
        kind: "playlist",
        title: "Empty",
        performer: null,
        tracks: [],
      }),
    ).toBeNull();
  });

  it("gives each loose track a group of its own", () => {
    const groups = burnGroupsFromTracks([track("1"), track("2")], ids());
    expect(shape(groups)).toEqual([["1"], ["2"]]);
    expect(groups[0]).toMatchObject({ kind: "track", title: "Album" });
  });
});

describe("removing", () => {
  it("removes a track and keeps its group whole", () => {
    const groups = [album("1", "2", "3")];
    expect(shape(removeBurnTrack(groups, entry(groups, "2")))).toEqual([
      ["1", "3"],
    ]);
  });

  it("drops a group once it's empty", () => {
    const groups = [album("1"), album("2")];
    expect(shape(removeBurnTrack(groups, entry(groups, "1")))).toEqual([["2"]]);
  });
});

describe("moving", () => {
  it("reorders inside a group without splitting it", () => {
    const groups = [album("1", "2", "3")];
    const down = moveBurnTrack(groups, entry(groups, "1"), {
      groupId: groups[0].id,
      index: 2,
    });
    expect(shape(down)).toEqual([["2", "1", "3"]]);
    const up = moveBurnTrack(groups, entry(groups, "3"), {
      groupId: groups[0].id,
      index: 0,
    });
    expect(shape(up)).toEqual([["3", "1", "2"]]);
  });

  it("splits the group where a track is dragged out of it", () => {
    const groups = [album("1", "2", "3"), album("4")];
    const next = moveBurnTrack(
      groups,
      entry(groups, "2"),
      { groupId: groups[1].id, index: 1 },
      ids(),
    );
    expect(shape(next)).toEqual([["1"], ["3"], ["4"], ["2"]]);
    // The halves keep the album's title; the moved track stands alone.
    expect(next[1]).toMatchObject({ kind: "album", title: "Album" });
    expect(next[3]).toMatchObject({ kind: "track" });
    expect(new Set(next.map((g) => g.id)).size).toBe(4);
  });

  it("splits a group a track is dropped into", () => {
    const groups = [album("1"), album("2", "3", "4")];
    const next = moveBurnTrack(
      groups,
      entry(groups, "1"),
      { groupId: groups[1].id, index: 1 },
      ids(),
    );
    expect(shape(next)).toEqual([["2"], ["1"], ["3", "4"]]);
  });

  it("does nothing for an unknown track or group", () => {
    const groups = [album("1", "2")];
    expect(
      moveBurnTrack(groups, "nope", { groupId: groups[0].id, index: 0 }),
    ).toBe(groups);
    expect(
      moveBurnTrack(groups, entry(groups, "1"), { groupId: "nope", index: 0 }),
    ).toBe(groups);
  });
});

describe("drops from the track list's new order", () => {
  /** The flat order after moving `trackId` to `to`. */
  function reordered(groups: BurnGroup[], trackId: string, to: number) {
    const order = groups.flatMap((g) => g.tracks.map((t) => t.entryId));
    const moving = entry(groups, trackId);
    const next = order.filter((id) => id !== moving);
    next.splice(to, 0, moving);
    return { order, next, moving };
  }

  it("finds the one entry a drag moved, either way", () => {
    expect(movedBurnEntryId(["a", "b", "c", "d"], ["b", "c", "a", "d"])).toBe(
      "a",
    );
    expect(movedBurnEntryId(["a", "b", "c", "d"], ["a", "d", "b", "c"])).toBe(
      "d",
    );
    expect(movedBurnEntryId(["a", "b"], ["a", "b"])).toBeNull();
  });

  it("keeps a track in its group while it stays next to one of its own", () => {
    const groups = [album("0"), album("1", "2", "3")];
    // Track 3 to the top of its group: the track above is another group's.
    const { next, moving } = reordered(groups, "3", 1);
    expect(burnDropTargetFromOrder(groups, next, moving)).toEqual({
      groupId: groups[1].id,
      index: 0,
    });
  });

  it("lands after the track above when it leaves its group", () => {
    const groups = [album("1", "2"), album("3", "4")];
    // Track 1 between 3 and 4: splits the second group around it.
    const { next, moving } = reordered(groups, "1", 2);
    const target = burnDropTargetFromOrder(groups, next, moving)!;
    expect(target).toEqual({ groupId: groups[1].id, index: 1 });
    expect(shape(moveBurnTrack(groups, moving, target, ids()))).toEqual([
      ["2"],
      ["3"],
      ["1"],
      ["4"],
    ]);
  });

  it("goes before everything at the very top", () => {
    const groups = [album("1", "2"), album("3")];
    const { next, moving } = reordered(groups, "3", 0);
    expect(burnDropTargetFromOrder(groups, next, moving)).toEqual({
      groupId: groups[0].id,
      index: 0,
    });
  });
});

describe("track list rows", () => {
  it("numbers entries as on the disc and shows their CD-Text", () => {
    const groups = [album("1", "2"), album("3")];
    const edited = updateBurnTrack(groups, entry(groups, "3"), {
      cdTextTitle: "Renamed",
    });
    const rows = burnListRows(edited);
    expect(rows.map((row) => [row.id, row.trackNumber, row.title])).toEqual([
      [entry(groups, "1"), 1, "Song 1"],
      [entry(groups, "2"), 2, "Song 2"],
      [entry(groups, "3"), 3, "Renamed"],
    ]);
  });
});

describe("drive downgrades", () => {
  it("drops only what the drive can't do", () => {
    expect(burnDowngrade(undefined)).toBe("none");
    expect(burnDowngrade({ sessionAtOnce: true, cdText: true })).toBe("none");
    expect(burnDowngrade({ sessionAtOnce: true, cdText: false })).toBe(
      "noCdText",
    );
    expect(burnDowngrade({ sessionAtOnce: false, cdText: true })).toBe(
      "trackAtOnce",
    );
  });
});

describe("CD-Text", () => {
  it("defaults the disc to the first group's album and artist", () => {
    expect(defaultBurnDiscText([album("1"), album("2")])).toEqual({
      title: "Album",
      performer: "Band",
    });
    expect(defaultBurnDiscText([])).toEqual({ title: null, performer: null });
  });

  it("edits a track's CD-Text without touching its library snapshot", () => {
    const groups = [album("1")];
    const next = updateBurnTrack(groups, entry(groups, "1"), {
      cdTextTitle: "Edited",
    });
    expect(next[0].tracks[0]).toMatchObject({
      title: "Song 1",
      cdTextTitle: "Edited",
    });
  });
});

describe("capacity", () => {
  it("adds 2 s before track 1 and before each later group, none inside a group", () => {
    const groups = [
      burnGroupFromSource(
        {
          kind: "album",
          title: "A",
          performer: null,
          tracks: [track("1", 100), track("2", 50)],
        },
        ids(),
      )!,
      ...burnGroupsFromTracks([track("3", 30)], ids()),
    ];
    const layout = burnLayout(groups);
    expect(layout.tracks.map((t) => [t.number, t.startSeconds])).toEqual([
      [1, 2],
      [2, 102],
      [3, 154],
    ]);
    expect(layout.totalSeconds).toBe(2 + 100 + 50 + 2 + 30);
  });

  it("counts a track of unknown length as zero", () => {
    expect(
      burnLayout(burnGroupsFromTracks([track("1", null)])).totalSeconds,
    ).toBe(2);
  });

  it("is empty with nothing on the list", () => {
    expect(burnLayout([])).toEqual({ tracks: [], totalSeconds: 0 });
  });

  it("adds a gap to every track on a drive that can't burn gapless", () => {
    const groups = [album("1", "2", "3")];
    const extra =
      burnLayout(groups, { gapless: false }).totalSeconds -
      burnLayout(groups).totalSeconds;
    expect(extra).toBeCloseTo((3 * 154) / 75 - 2);
  });

  it("knows which lists no disc can hold", () => {
    const list = (...seconds: (number | null)[]) =>
      burnGroupsFromTracks(seconds.map((s, i) => track(String(i), s)));
    expect(burnListProblem(list(60, null, 4))).toBeNull();
    expect(burnListProblem(list(60, 3.9))).toEqual({
      kind: "trackTooShort",
      number: 2,
    });
    expect(burnListProblem(list(...Array(100).fill(60)))).toEqual({
      kind: "tooManyTracks",
    });
  });

  it("fits when the sectors needed are at most the free sectors", () => {
    expect(burnListFits(60, 60 * 75)).toBe(true);
    expect(burnListFits(60.01, 60 * 75)).toBe(false);
    expect(burnListFits(5000, null)).toBe(true);
  });
});

describe("a burn's progress on the rows", () => {
  const rows = ["a", "b", "c"];
  const at = (change: Parameters<typeof burnState>[0]) =>
    burnRowProgress(burnState(change), rows);

  it("marks the written tracks and the one being written", () => {
    expect(at({})).toEqual({
      pendingIds: new Set(["b", "c"]),
      activeId: "b",
      writtenIds: new Set(["a"]),
    });
  });

  it("has every track waiting until one is really being written", () => {
    for (const change of [
      { phase: { name: "preparingAudio" } },
      { phase: { name: "calibrating" } },
      { phase: { name: "leadIn" } },
      { pass: "test" },
      { pass: "test", phase: { name: "finishing" } },
      { status: "needsDisc", pass: "test" },
    ] as const) {
      expect(at(change)).toEqual({ pendingIds: new Set(rows), activeId: null });
    }
  });

  it("has every track written once the disc is being finished, or is done", () => {
    for (const change of [
      { phase: { name: "finishing" } },
      { status: "finished" },
    ] as const) {
      expect(at(change).writtenIds).toEqual(new Set(rows));
    }
  });

  it("marks nothing when the burn didn't make it, or isn't of this list", () => {
    expect(at({ status: "failed" })).toEqual({ activeId: null });
    expect(at({ trackCount: 4 })).toEqual({ activeId: null });
  });
});
