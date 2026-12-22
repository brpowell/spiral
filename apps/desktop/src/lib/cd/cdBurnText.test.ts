import { describe, expect, it } from "vitest";
import enLibrary from "@/locales/en/library.json";
import { burnError, burnState } from "./cdBurnTestState";
import {
  burnErrorText,
  burnNeedsAttention,
  burnPhaseText,
  burnSpeedLabel,
  burnTimeLeftText,
  burnTitleNotes,
} from "./cdBurnText";
import type { CdBurnErrorCode } from "@/types/cdBurn";

describe("burn errors", () => {
  it("say where it went wrong and what to do", () => {
    expect(burnErrorText(burnError())).toBe(
      "Writing failed at 34:12, unfortunately making the disc unusable. It may have been faulty to begin with. Try a new disc, or a lower write speed.",
    );
  });

  it("only call the disc unusable when it is", () => {
    expect(burnErrorText(burnError({ discSpoiled: false }))).toBe(
      "Writing failed at 34:12. The disc may be faulty. Try a new disc, or a lower write speed.",
    );
    expect(
      burnErrorText(burnError({ code: "driveGone", retry: "checkDrive" })),
    ).toBe(
      "The drive was disconnected. The disc can't be used anymore. Check the drive's cable, then try again.",
    );
  });

  it("don't repeat advice the text already gives", () => {
    expect(
      burnErrorText(
        burnError({
          code: "trackUnreadable",
          track: 4,
          retry: "sameDisc",
          discSpoiled: false,
        }),
      ),
    ).toBe(
      "Track 4 couldn't be read. Check that its file plays, or remove it from the list.",
    );
  });

  it("have a text for every code, never the backend's", () => {
    const codes = Object.keys(enLibrary.cd.burn.errors).filter(
      (code) => code !== "writeFailedAt",
    ) as CdBurnErrorCode[];
    for (const code of codes) {
      const text = burnErrorText(burnError({ code, sector: null, track: 1 }));
      expect(text).not.toContain("Burn failed at");
      expect(text).not.toContain("library:");
    }
  });
});

describe("burn progress", () => {
  it("doesn't say writing while the laser is off", () => {
    const phase = { name: "track", number: 2, of: 3 } as const;
    expect(burnPhaseText(phase, "test")).toBe("Testing track 2 of 3…");
    expect(burnPhaseText(phase, "burn")).toBe("Writing track 2 of 3…");
  });

  it("says the time left while writing, rounded up", () => {
    const left = (change: Parameters<typeof burnState>[0]) =>
      burnTimeLeftText(burnState(change));
    expect(left({ secondsLeft: 95 })).toBe("About 2m left");
    expect(left({ secondsLeft: 42 })).toBe("About 50s left");
    expect(left({ secondsLeft: null })).toBeNull();
    expect(left({ phase: { name: "verifying" }, secondsLeft: 30 })).toBeNull();
  });

  it("names speeds as drives do", () => {
    expect(burnSpeedLabel(4234)).toBe("24x");
    expect(burnSpeedLabel(706)).toBe("4x");
  });
});

describe("changed CD-Text", () => {
  const changes = [
    { track: 0, field: "title", kind: "transliterated", written: "Uber" },
    { track: 2, field: "title", kind: "truncatedForSpace", written: "Long" },
    { track: 2, field: "performer", kind: "droppedForSpace" },
    { track: 1, field: "isrc", kind: "droppedInvalid" },
  ] as const;

  const rows = [
    { id: "a", title: "One", artist: "Band" },
    { id: "b", title: "Longer", artist: "Band" },
  ];

  it("marks the tracks it is about", () => {
    const notes = burnTitleNotes([...changes], rows);
    expect([...notes.keys()]).toEqual(["b"]);
    expect(notes.get("b")).toContain("“Long”. The artist");
  });

  it("says nothing when only quotes, dashes and the like turn plain", () => {
    const notes = burnTitleNotes(
      [
        {
          track: 1,
          field: "title",
          kind: "transliterated",
          written: "Adam's Song",
        },
        {
          track: 1,
          field: "performer",
          kind: "transliterated",
          written: "blink-182",
        },
        {
          track: 2,
          field: "title",
          kind: "transliterated",
          written: "Uber...",
        },
      ],
      [
        { id: "a", title: "Adam\u2019s Song", artist: "blink\u2010182" },
        { id: "b", title: "\u00dcber\u2026", artist: "Band" },
      ],
    );
    expect([...notes.keys()]).toEqual(["b"]);
    expect(notes.get("b")).toContain("“Uber...”");
  });
});

it("a burn with a failed check needs attention, a skipped one doesn't", () => {
  const checked = (audio: "failed" | "skipped") =>
    burnState({
      status: "finished",
      verification: { trackList: "passed", cdText: "passed", audio },
    });
  expect(burnNeedsAttention(checked("failed"))).toBe(true);
  expect(burnNeedsAttention(checked("skipped"))).toBe(false);
});
