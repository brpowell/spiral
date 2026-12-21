import { describe, expect, it } from "vitest";
import type { Album } from "@/types/album";
import type { Playlist } from "@/types/playlist";
import type { Track } from "@/types/track";
import {
  albumBurnSource,
  burnDropTargetFromRows,
  burnGroupFromSource,
  burnGroupsFromTracks,
  burnLayout,
  burnListFits,
  burnRowIds,
  defaultBurnDiscText,
  moveBurnTrack,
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

describe("drop targets from the dragged row order", () => {
  it("lands after the row above", () => {
    const groups = [album("1", "2"), album("3", "4")];
    const rows = burnRowIds(groups);
    expect(rows).toEqual([
      `group:${groups[0].id}`,
      `track:${entry(groups, "1")}`,
      `track:${entry(groups, "2")}`,
      `group:${groups[1].id}`,
      `track:${entry(groups, "3")}`,
      `track:${entry(groups, "4")}`,
    ]);

    // Track 1 dragged below the second group's header.
    const moved = [rows[0], rows[2], rows[3], rows[1], rows[4], rows[5]];
    expect(burnDropTargetFromRows(groups, moved, entry(groups, "1"))).toEqual({
      groupId: groups[1].id,
      index: 0,
    });

    // Track 4 dragged after track 1.
    const after = [rows[0], rows[1], rows[5], rows[2], rows[3], rows[4]];
    expect(burnDropTargetFromRows(groups, after, entry(groups, "4"))).toEqual({
      groupId: groups[0].id,
      index: 1,
    });
  });

  it("puts a track dragged to the very top before the first group", () => {
    const groups = [album("1", "2")];
    const rows = burnRowIds(groups);
    const top = [rows[2], rows[0], rows[1]];
    expect(burnDropTargetFromRows(groups, top, entry(groups, "2"))).toEqual({
      groupId: groups[0].id,
      index: 0,
    });
  });

  it("gives a lone track no header row", () => {
    const groups = [album("1")];
    expect(burnRowIds(groups)).toEqual([`track:${entry(groups, "1")}`]);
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

  it("fits when the sectors needed are at most the free sectors", () => {
    expect(burnListFits(60, 60 * 75)).toBe(true);
    expect(burnListFits(60.01, 60 * 75)).toBe(false);
    expect(burnListFits(5000, null)).toBe(true);
  });
});
