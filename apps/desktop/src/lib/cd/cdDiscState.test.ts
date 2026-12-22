import { describe, expect, it } from "vitest";
import type { CdDisc } from "@/types/cd";
import {
  discCapacity,
  discFreeSeconds,
  isAudioDisc,
  isBlankDisc,
} from "./cdDiscState";

const blank: CdDisc = {
  driveId: "disk4",
  state: "blank",
  freeSectors: 359_849,
  rewritable: false,
  tracks: [],
};

describe("cdDiscState", () => {
  it("rounds a disc's size to what's printed on it", () => {
    expect(discCapacity(359_849)).toEqual({ megabytes: 700, minutes: 80 });
    expect(discCapacity(359_843)).toEqual({ megabytes: 700, minutes: 80 });
    expect(discCapacity(333_000)).toEqual({ megabytes: 650, minutes: 74 });
  });

  it("treats discs without a state as audio", () => {
    expect(isAudioDisc({ driveId: "disk4", tracks: [] })).toBe(true);
    expect(isAudioDisc({ driveId: "disk4", state: "audio", tracks: [] })).toBe(
      true,
    );
  });

  it("recognizes blank discs", () => {
    expect(isAudioDisc(blank)).toBe(false);
    expect(isBlankDisc(blank)).toBe(true);
    expect(isBlankDisc(null)).toBe(false);
    expect(isBlankDisc({ driveId: "disk4", tracks: [] })).toBe(false);
  });

  it("converts free sectors to seconds of audio", () => {
    expect(discFreeSeconds(blank)).toBe(4797);
    expect(discFreeSeconds({ ...blank, freeSectors: null })).toBeNull();
    expect(discFreeSeconds({ ...blank, freeSectors: 0 })).toBeNull();
  });
});
