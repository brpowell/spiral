import { afterEach, describe, expect, it } from "vitest";
import { useNavigationStore } from "./useNavigationStore";

const nav = () => useNavigationStore.getState();

describe("useNavigationStore device page", () => {
  afterEach(() => nav().setView("library"));

  it("opens a device in place of any other page", () => {
    nav().setView("albums");
    nav().openCdDrive("disk2");
    nav().openDevice("phone");
    expect(nav()).toMatchObject({
      view: "albums",
      deviceId: "phone",
      cdDriveId: null,
      playlistId: null,
      albumKey: null,
      artistKey: null,
      genreKey: null,
    });
  });

  it("closes back to the sidebar view", () => {
    nav().setView("artists");
    nav().openDevice("phone");
    nav().closeDevice();
    expect(nav()).toMatchObject({ view: "artists", deviceId: null });
  });

  it("leaves the device page for any other page", () => {
    const leave = [
      () => nav().setView("genres"),
      () => nav().openAlbum("a"),
      () => nav().openArtist("a"),
      () => nav().openGenre("g", "Rock"),
      () => nav().openPlaylist("p"),
      () => nav().openCdDrive("disk2"),
    ];
    for (const go of leave) {
      nav().openDevice("phone");
      go();
      expect(nav().deviceId).toBeNull();
    }
  });
});
