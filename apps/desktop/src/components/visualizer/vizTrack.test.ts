import { describe, expect, it } from "vitest";
import {
  EMPTY_VIZ_TRACK,
  PREVIEW_TRACK_ID,
  materializeVizTrack,
  registerVizImage,
  retainVizImages,
  splitVizTrack,
  vizTrackCredits,
  withPreviewTrackIdentity,
  type VizFrameTrack,
} from "./vizTrack";
import type { TrackGroupKeys } from "@/lib/grouping/libraryGroups";

function bitmap(id: string): ImageBitmap {
  const value = { id, close() {} } as unknown as ImageBitmap;
  registerVizImage(id, value);
  return value;
}

describe("vizTrackCredits", () => {
  const keys = (
    performers: { key: string; name: string; known: boolean }[],
  ): TrackGroupKeys => ({
    albumKey: "a",
    albumKnown: true,
    albumArtistKey: "x",
    albumArtistKnown: true,
    performers,
  });

  it("keeps the performers' credit order and keys", () => {
    expect(
      vizTrackCredits(
        keys([
          { key: "Portishead", name: "Portishead", known: true },
          { key: "Massive Attack", name: "Massive Attack", known: true },
        ]),
      ),
    ).toEqual([
      { name: "Portishead", key: "Portishead" },
      { name: "Massive Attack", key: "Massive Attack" },
    ]);
  });

  it("leaves out the unknown artist", () => {
    expect(
      vizTrackCredits(keys([{ key: "?", name: "Unknown", known: false }])),
    ).toEqual([]);
  });

  it("returns no artists until the keys are known", () => {
    expect(vizTrackCredits(undefined)).toEqual([]);
  });
});

describe("splitVizTrack", () => {
  it("keeps names on the wire and bitmaps in the media payload", () => {
    const art = bitmap("/art/front.jpg");
    const portrait = bitmap("/artists/bjork.jpg");
    const track: VizFrameTrack = {
      id: "7",
      title: "Hyperballad",
      album: "Post",
      art,
      artColors: ["#e05090"],
      artists: [
        { name: "Björk", portrait },
        { name: "Björk", portrait },
      ],
    };

    const split = splitVizTrack(track);
    const artId = split.wire.artId;
    const portraitId = split.wire.artists[0]?.portraitId;

    expect(artId).toMatch(/^img-\d+$/);
    expect(portraitId).toMatch(/^img-\d+$/);
    expect(portraitId).not.toBe(artId);
    expect(split.wire).toEqual({
      id: "7",
      title: "Hyperballad",
      album: "Post",
      artId,
      artColors: ["#e05090"],
      artists: [
        { name: "Björk", portraitId },
        { name: "Björk", portraitId },
      ],
    });
    expect(split.media.art).toEqual({ id: artId, bitmap: art });
    expect(split.media.portraits).toEqual([
      { id: portraitId, bitmap: portrait },
    ]);
  });

  it("never puts image file paths on the wire", () => {
    const track: VizFrameTrack = {
      id: "8",
      title: "Joga",
      album: "Homogenic",
      art: bitmap("/Users/me/Music/Björk/Homogenic/cover.jpg"),
      artColors: [],
      artists: [
        { name: "Björk", portrait: bitmap("/Users/me/Artists/bjork.jpg") },
      ],
    };
    const split = splitVizTrack(track);
    const serialized =
      JSON.stringify(split.wire) +
      JSON.stringify([
        split.media.art?.id,
        ...split.media.portraits.map((p) => p.id),
      ]);
    expect(serialized).not.toContain("/Users/me");
  });

  it("gives every decode of the same image path the same id", () => {
    const first = bitmap("/art/same.jpg");
    const second = bitmap("/art/same.jpg");
    const track = (art: ImageBitmap): VizFrameTrack => ({
      id: "1",
      title: "",
      album: null,
      art,
      artColors: [],
      artists: [],
    });
    expect(splitVizTrack(track(first)).wire.artId).toBe(
      splitVizTrack(track(second)).wire.artId,
    );
  });

  it("omits a bitmap that was never registered", () => {
    const track: VizFrameTrack = {
      id: null,
      title: "Untitled",
      album: null,
      art: { close() {} } as unknown as ImageBitmap,
      artColors: [],
      artists: [],
    };
    const split = splitVizTrack(track);
    expect(split.wire.artId).toBeNull();
    expect(split.media.art).toBeNull();
  });
});

describe("materializeVizTrack", () => {
  it("attaches cached bitmaps and leaves missing images null", () => {
    const art = bitmap("/art/front.jpg");
    const materialized = materializeVizTrack(
      {
        id: "7",
        title: "Hyperballad",
        album: "Post",
        artId: "/art/front.jpg",
        artColors: ["#e05090"],
        artists: [
          { name: "Björk", portraitId: "/artists/missing.jpg" },
          { name: "Guest", portraitId: null },
        ],
      },
      new Map([["/art/front.jpg", art]]),
      new Map(),
    );

    expect(materialized.art).toBe(art);
    expect(materialized.artists).toEqual([
      { name: "Björk", portrait: null },
      { name: "Guest", portrait: null },
    ]);
  });
});

describe("retainVizImages", () => {
  it("closes bitmaps the current track no longer uses", () => {
    const closed: string[] = [];
    const keep = { close() {} } as unknown as ImageBitmap;
    const drop = {
      close() {
        closed.push("drop");
      },
    } as unknown as ImageBitmap;
    const bitmaps = new Map<string, ImageBitmap>([
      ["/keep.jpg", keep],
      ["/drop.jpg", drop],
    ]);

    retainVizImages(bitmaps, new Set(["/keep.jpg"]));

    expect(closed).toEqual(["drop"]);
    expect([...bitmaps.keys()]).toEqual(["/keep.jpg"]);
  });
});

describe("withPreviewTrackIdentity", () => {
  it("gives an empty track a preview identity and keeps its colours", () => {
    const track = withPreviewTrackIdentity({
      ...EMPTY_VIZ_TRACK,
      artColors: ["#112233"],
    });
    expect(track.id).toBe(PREVIEW_TRACK_ID);
    expect(track.title).not.toBe("");
    expect(track.artColors).toEqual(["#112233"]);
  });

  it("leaves a loaded track alone", () => {
    const loaded: VizFrameTrack = {
      ...EMPTY_VIZ_TRACK,
      id: "42",
      title: "Real Song",
    };
    expect(withPreviewTrackIdentity(loaded)).toBe(loaded);
  });
});
