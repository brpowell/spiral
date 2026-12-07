import { describe, expect, it } from "vitest";
import { resolveSkinTooltip } from "./skinTooltips";
import { minimalBindState } from "@/test/skinBindFixtures";
import type { Track } from "@/types/track";

function track(): Track {
  return {
    id: "1",
    title: "Track",
    artist: "Artist",
    album: "Album",
    albumArtist: null,
    trackNumber: null,
    totalTracks: null,
    discNumber: null,
    totalDiscs: null,
    year: null,
    genre: null,
    durationSeconds: 296,
    sampleRate: null,
    bitrate: null,
    codec: null,
    filePath: "/a.mp3",
    artPath: null,
    dateAdded: "",
    playCount: 0,
    lastPlayedAt: null,
    rating: 0,
  };
}

describe("resolveSkinTooltip", () => {
  it("prefers tooltipWhen over tooltip and defaults", () => {
    const state = minimalBindState({ muted: true });
    expect(
      resolveSkinTooltip(
        {
          action: "player.toggleMute",
          tooltip: "Mute",
          tooltipWhen: { "player.muted": "Unmute" },
        },
        state,
      ),
    ).toBe("Unmute");
  });

  it("interpolates bind placeholders in tooltip templates", () => {
    const state = minimalBindState({
      positionSeconds: 83,
      currentTrack: track(),
    });
    expect(
      resolveSkinTooltip(
        { tooltip: "{player.positionLabel} / {player.durationLabel}" },
        state,
      ),
    ).toBe("1:23 / 4:56");
  });

  it("derives mute/play defaults from bind state", () => {
    expect(
      resolveSkinTooltip({ action: "player.toggleMute" }, minimalBindState()),
    ).toBe("Mute");
    expect(
      resolveSkinTooltip(
        { action: "player.toggleMute" },
        minimalBindState({ muted: true }),
      ),
    ).toBe("Unmute");
    expect(
      resolveSkinTooltip(
        { action: "player.togglePlayPause" },
        minimalBindState({ playbackState: "playing" }),
      ),
    ).toBe("Pause");
    expect(
      resolveSkinTooltip({ action: "player.stop" }, minimalBindState()),
    ).toBe("Stop");
  });

  it("formats slider tooltips from live ratio", () => {
    expect(
      resolveSkinTooltip({}, minimalBindState(), {
        sliderMode: "volume",
        ratio: 0.72,
      }),
    ).toBe("Volume: 72%");
    expect(
      resolveSkinTooltip({}, minimalBindState(), {
        sliderMode: "balance",
        ratio: 0.7,
      }),
    ).toBe("Balance: R40");
    expect(
      resolveSkinTooltip({}, minimalBindState(), {
        sliderMode: "balance",
        ratio: 0.5,
      }),
    ).toBe("Balance: Center");
  });

  it("formats EQ band and digit-time defaults with live values", () => {
    const state = minimalBindState({
      positionSeconds: 83,
      currentTrack: track(),
    });
    expect(
      resolveSkinTooltip({}, state, {
        sliderMode: "eq",
        eqBand: 6,
        ratio: 0.75,
      }),
    ).toBe("1k: +6.0 dB");
    expect(resolveSkinTooltip({}, state, { showElapsed: true })).toBe(
      "Elapsed: 1:23 (click for remaining)",
    );
    expect(resolveSkinTooltip({}, state, { showElapsed: false })).toBe(
      "Remaining: -3:33 (click for elapsed)",
    );
  });

  it("formats view and repeat defaults from bind state", () => {
    expect(
      resolveSkinTooltip(
        { action: "skin.toggleView", viewId: "playlist" },
        minimalBindState(),
      ),
    ).toBe("Open playlist");
    expect(
      resolveSkinTooltip(
        { action: "skin.toggleView", viewId: "playlist" },
        minimalBindState({ openAuxiliaryViews: ["playlist"] }),
      ),
    ).toBe("Close playlist");
    expect(
      resolveSkinTooltip(
        { action: "player.cycleRepeat" },
        minimalBindState({ repeatMode: "one" }),
      ),
    ).toBe("Repeat: Repeat one");
  });
});
