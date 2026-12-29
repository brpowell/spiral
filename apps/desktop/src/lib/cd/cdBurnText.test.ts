import { describe, expect, it } from "vitest";
import enLibrary from "@/locales/en/library.json";
import { burnError, burnState } from "./cdBurnTestState";
import {
  burnErrorText,
  burnNeedsAttention,
  burnStepText,
  burnSpeedLabel,
  burnTitleNotes,
  discWritten,
} from "./cdBurnText";
import type { CdBurnErrorCode, CdBurnState } from "@/types/cdBurn";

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
      "The drive was disconnected. The disc can no longer be used. Check the drive's cable, then try again.",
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
      "Track 4 couldn't be read. Its file may be damaged. Replace it, or remove it from the list.",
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
  const text = (change: Parameters<typeof burnState>[0]) =>
    burnStepText(burnState(change));

  it("doesn't say writing while the laser is off", () => {
    const track = { phase: { name: "track", number: 2, of: 3 } } as const;
    expect(text({ ...track, pass: "burn" })).toMatch(/^Writing tracks/);
    expect(text({ ...track, pass: "test" })).toMatch(/^Testing tracks/);
    for (const name of ["calibrating", "leadIn", "leadOut", "finishing"]) {
      const phase = { name } as CdBurnState["phase"];
      expect(text({ phase, pass: "test" })).toMatch(/the test…$/);
    }
  });

  it("groups the drive's short phases", () => {
    const step = (name: CdBurnState["phase"]["name"]) =>
      text({ phase: { name }, secondsLeft: null });
    expect(step("preparingAudio")).toBe("Preparing the audio…");
    expect(step("calibrating")).toBe("Starting the write…");
    expect(step("leadIn")).toBe("Starting the write…");
    expect(step("leadOut")).toBe("Finalizing the disc…");
    expect(step("finishing")).toBe("Finalizing the disc…");
  });

  it("says the time left while writing tracks, rounded up", () => {
    expect(text({ secondsLeft: 95 })).toBe("Writing tracks, about 2m left");
    expect(text({ secondsLeft: 42 })).toBe("Writing tracks, about 50s left");
    expect(text({ secondsLeft: 0 })).toBe("Writing tracks, about 10s left");
    expect(text({ secondsLeft: null })).toBe("Writing tracks…");
  });

  it("says the time left while preparing the audio and verifying", () => {
    const left = (name: "preparingAudio" | "verifying") =>
      text({ phase: { name }, secondsLeft: 42 });
    expect(left("preparingAudio")).toBe("Preparing audio, about 50s left");
    expect(left("verifying")).toBe("Verifying result, about 50s left");
  });

  it("knows how much of the disc is written", () => {
    const written = (change: Parameters<typeof burnState>[0]) =>
      discWritten(burnState(change));
    expect(written({ phase: { name: "preparingAudio" } })).toBe(0);
    expect(written({ phase: { name: "leadIn" } })).toBe(0);
    expect(written({ progress: 0.4 })).toBe(0.4);
    expect(written({ progress: 0.4, pass: "test" })).toBe(0);
    expect(written({ phase: { name: "finishing" }, progress: null })).toBe(1);
    expect(written({ phase: { name: "verifying" }, progress: 0.1 })).toBe(1);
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
