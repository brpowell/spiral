import { describe, expect, it } from "vitest";
import { mainContentKey, type MainContentNav } from "./mainContentKey";

const none: MainContentNav = {
  view: "albums",
  albumKey: null,
  artistKey: null,
  genreKey: null,
  playlistId: null,
  cdDriveId: null,
  deviceId: null,
  cdBurnOpen: false,
};

describe("mainContentKey", () => {
  it("is the sidebar view when no detail page is open", () => {
    expect(mainContentKey(none)).toBe("albums");
  });

  it("names the open detail page", () => {
    expect(mainContentKey({ ...none, deviceId: "phone" })).toBe("device-phone");
    expect(mainContentKey({ ...none, cdDriveId: "disk2" })).toBe("cd-disk2");
    expect(mainContentKey({ ...none, playlistId: "p" })).toBe("playlist-p");
    expect(mainContentKey({ ...none, albumKey: "a" })).toBe("album-a");
    expect(mainContentKey({ ...none, artistKey: "r" })).toBe("artist-r");
    expect(mainContentKey({ ...none, view: "genres", genreKey: "g" })).toBe(
      "genre-g",
    );
  });

  it("only counts a genre inside the genres view", () => {
    expect(mainContentKey({ ...none, genreKey: "g" })).toBe("albums");
  });

  it("prefers the page shown over the one behind it", () => {
    expect(mainContentKey({ ...none, deviceId: "phone", albumKey: "a" })).toBe(
      "device-phone",
    );
    expect(mainContentKey({ ...none, albumKey: "a", artistKey: "r" })).toBe(
      "album-a",
    );
  });
});
