import { describe, expect, it } from "vitest";
import enLibrary from "@/locales/en/library.json";
import { burnError, burnState } from "./cdBurnTestState";
import {
  burnDiscFate,
  burnErrorText,
  burnNeedsAttention,
  burnPhaseText,
  burnSpeedLabel,
  burnTextChangeLines,
  burnTimeLeftText,
  burnTitleNotes,
} from "./cdBurnText";
import type { CdBurnErrorCode } from "@/types/cdBurn";

describe("burn errors", () => {
  it("say where it went wrong and what to do", () => {
    expect(burnErrorText(burnError())).toBe(
      "Writing failed at 34:12. The disc may be faulty. Try a new disc or a lower speed.",
    );
  });

  it("don't repeat advice the text already gives", () => {
    expect(
      burnErrorText(
        burnError({ code: "trackUnreadable", track: 4, retry: "sameDisc" }),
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

  it("say what became of the disc once the drive had started on it", () => {
    expect(burnDiscFate(burnError())).toBe("This disc can't be used anymore.");
    expect(burnDiscFate(burnError({ discSpoiled: false }))).toBe(
      "The disc is still blank.",
    );
    expect(
      burnDiscFate(
        burnError({ discSpoiled: false, phase: { name: "preparingAudio" } }),
      ),
    ).toBeNull();
  });
});

describe("burn progress", () => {
  it("doesn't say writing while the laser is off", () => {
    const phase = { name: "track", number: 2, of: 3 } as const;
    expect(burnPhaseText(phase, "test")).toBe("Testing track 2 of 3…");
    expect(burnPhaseText(phase, "burn")).toBe("Writing track 2 of 3…");
  });

  it("rounds the time left up", () => {
    const left = (secondsLeft: number | null) =>
      burnTimeLeftText(burnState({ secondsLeft }));
    expect(left(95)).toBe("About 2m left");
    expect(left(42)).toBe("About 50s left");
    expect(left(null)).toBeNull();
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

  it("lists what the disc says instead", () => {
    expect(burnTextChangeLines([...changes])).toEqual([
      "Disc: The title goes on the disc as “Uber”.",
      "Track 2: The title goes on the disc as “Long”.",
      "Track 2: The artist can't be written on a CD, or doesn't fit, so it's left out.",
    ]);
  });

  it("marks the tracks it is about", () => {
    const notes = burnTitleNotes([...changes], ["a", "b"]);
    expect([...notes.keys()]).toEqual(["b"]);
    expect(notes.get("b")).toContain("“Long”. The artist");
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
