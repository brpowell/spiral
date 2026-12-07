import { describe, expect, it } from "vitest";
import { testGroups } from "@/test/libraryGroups";
import type { Track } from "@/types/track";
import { topAlbumForGenre } from "./genreTopAlbum";

let nextId = 1;
function track(artPath: string | null, id = nextId++): Track {
  return { id: String(id), title: `t${id}`, artPath, genre: "Rock" } as Track;
}

/** Library groups with one album per title, shown with its first track's art. */
function groups(albums: Record<string, Track[]>) {
  return testGroups({
    albums: Object.entries(albums).map(([title, tracks]) => ({
      key: `${title}\0A`,
      title,
      tracks,
      artTrack: tracks.find((t) => t.artPath != null),
    })),
  });
}

describe("topAlbumForGenre", () => {
  it("picks the album with the most listening among the genre's tracks", () => {
    const a1 = track("a.jpg");
    const a2 = track("a.jpg");
    const b1 = track("b.jpg");
    const scores = new Map([
      [a1.id, 1],
      [a2.id, 1],
      [b1.id, 10],
    ]);
    const library = groups({ Alpha: [a1, a2], Beta: [b1] });
    const top = topAlbumForGenre({ tracks: [a1, a2, b1] }, scores, library);
    expect(top?.title).toBe("Beta");
  });

  it("ignores popular albums that have no artwork", () => {
    const loud = track(null);
    const quiet = track("q.jpg");
    const scores = new Map([
      [loud.id, 100],
      [quiet.id, 1],
    ]);
    const library = groups({ Loud: [loud], Quiet: [quiet] });
    expect(
      topAlbumForGenre({ tracks: [loud, quiet] }, scores, library)?.title,
    ).toBe("Quiet");
  });

  it("falls back to the largest album when nothing has been played", () => {
    const small = track("s.jpg");
    const big = [track("b.jpg"), track("b.jpg")];
    const library = groups({ Small: [small], Big: big });
    const top = topAlbumForGenre(
      { tracks: [small, ...big] },
      new Map(),
      library,
    );
    expect(top?.title).toBe("Big");
  });

  it("counts only the album's tracks in the genre", () => {
    const inGenre = track("a.jpg");
    const other = [track("a.jpg"), track("a.jpg")];
    const library = groups({ Alpha: [inGenre, ...other] });
    const top = topAlbumForGenre({ tracks: [inGenre] }, new Map(), library);
    expect(top?.tracks).toEqual([inGenre]);
    expect(top?.artPath).toBe("a.jpg");
  });

  it("is null when no album has artwork", () => {
    const x = track(null);
    expect(
      topAlbumForGenre({ tracks: [x] }, new Map(), groups({ X: [x] })),
    ).toBeNull();
    expect(topAlbumForGenre({ tracks: [] }, new Map(), groups({}))).toBeNull();
  });
});
