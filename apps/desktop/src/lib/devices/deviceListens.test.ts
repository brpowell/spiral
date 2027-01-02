import { beforeEach, describe, expect, it } from "vitest";
import { usePlayerStore } from "@/store/usePlayerStore";
import { usePopularityStore } from "@/store/usePopularityStore";
import type { Track } from "@/types/track";
import { applyDeviceListens } from "./deviceListens";

const track = (id: string): Track =>
  ({ id, title: id, playCount: 1, lastPlayedAt: null }) as Track;

describe("applyDeviceListens", () => {
  beforeEach(() => {
    usePlayerStore.setState({ library: [track("a"), track("b")] });
  });

  it("updates the tracks that gained plays and refreshes scores", () => {
    const before = usePopularityStore.getState().version;
    const [, untouched] = usePlayerStore.getState().library;

    applyDeviceListens([
      { trackId: "a", playCount: 4, lastPlayedAt: "2026-07-13T12:03:00.000Z" },
      // Not loaded yet.
      { trackId: "gone", playCount: 1, lastPlayedAt: null },
    ]);

    const [a, b] = usePlayerStore.getState().library;
    expect(a).toMatchObject({
      title: "a",
      playCount: 4,
      lastPlayedAt: "2026-07-13T12:03:00.000Z",
    });
    expect(b).toBe(untouched);
    expect(usePopularityStore.getState().version).toBe(before + 1);
  });
});
