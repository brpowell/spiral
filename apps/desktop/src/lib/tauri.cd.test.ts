import { beforeEach, describe, expect, it, vi } from "vitest";

const { mockInvoke } = vi.hoisted(() => ({ mockInvoke: vi.fn() }));

vi.mock("@tauri-apps/api/core", () => ({
  Channel: class {},
  invoke: mockInvoke,
}));

vi.mock("@tauri-apps/plugin-opener", () => ({
  revealItemInDir: vi.fn(),
}));

import { getDiscInfo } from "./tauri";

describe("getDiscInfo", () => {
  beforeEach(() => {
    mockInvoke.mockReset();
  });

  it("keeps the blank disc state, free space and rewritable flag", async () => {
    // The payload Rust sends for a blank CD-R (captured from a real drive).
    mockInvoke.mockResolvedValue({
      driveId: "disk6",
      state: "blank",
      freeSectors: 359_843,
      rewritable: false,
      writeCapabilities: { sessionAtOnce: true, cdText: false },
      tracks: [],
    });

    expect(await getDiscInfo("disk6")).toEqual({
      driveId: "disk6",
      state: "blank",
      freeSectors: 359_843,
      rewritable: false,
      writeCapabilities: { sessionAtOnce: true, cdText: false },
      discId: null,
      album: null,
      artist: null,
      tracks: [],
    });
  });

  it("reads an audio disc as before", async () => {
    mockInvoke.mockResolvedValue({
      driveId: "disk6",
      state: "audio",
      rewritable: false,
      discId: "abc",
      tracks: [{ number: 1, title: "Track 1", durationSeconds: 180 }],
    });

    const disc = await getDiscInfo("disk6");
    expect(disc?.state).toBe("audio");
    expect(disc?.discId).toBe("abc");
    expect(disc?.freeSectors).toBeNull();
    expect(disc?.tracks).toHaveLength(1);
  });

  it("treats a missing or unknown state as audio", async () => {
    mockInvoke.mockResolvedValue({ driveId: "disk6", tracks: [] });
    expect((await getDiscInfo("disk6"))?.state).toBe("audio");

    mockInvoke.mockResolvedValue({ driveId: "disk6", state: "x", tracks: [] });
    expect((await getDiscInfo("disk6"))?.state).toBe("audio");
  });
});
