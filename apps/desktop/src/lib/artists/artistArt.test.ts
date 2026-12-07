import { describe, expect, it } from "vitest";
import { isAlbumArtOverride, artistArtCacheKey } from "./artistArt";

describe("isAlbumArtOverride", () => {
  it("treats front.* as canonical", () => {
    expect(isAlbumArtOverride("/lib/Artwork/albums/A/B/front.jpg")).toBe(false);
  });

  it("treats typed track files as overrides", () => {
    expect(
      isAlbumArtOverride("/lib/Artwork/albums/A/B/03 - Song - front.jpg"),
    ).toBe(true);
  });
});

describe("artistArtCacheKey", () => {
  it("prefixes artist keys", () => {
    expect(artistArtCacheKey("Daft Punk")).toBe("artist:Daft Punk");
  });
});
