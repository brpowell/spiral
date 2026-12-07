import type { ArtistBrowseMode } from "@/lib/artists/artists";
import type { TrackGroupKeys } from "@/lib/grouping/libraryGroups";

// Every key here comes from Rust (`spiral-grouping`): a library track's from
// the library grouping, another track's (a CD's) from `get_grouping_keys`.
// `keys` is undefined for a track neither has keyed (yet): it links nowhere.

export interface TrackArtistLink {
  name: string;
  key: string;
  linkable: boolean;
}

function isKeyLinkable(
  key: string,
  linkableArtistKeys: ReadonlySet<string> | undefined,
): boolean {
  return linkableArtistKeys == null || linkableArtistKeys.has(key);
}

/** Per-artist links for the track list artist column: one per credited performer. */
export function artistLinksForTrack(
  keys: TrackGroupKeys | undefined,
  linkableArtistKeys?: ReadonlySet<string>,
): TrackArtistLink[] {
  if (keys == null) return [];
  return keys.performers
    .filter((performer) => performer.known)
    .map((performer) => ({
      name: performer.name,
      key: performer.key,
      linkable: isKeyLinkable(performer.key, linkableArtistKeys),
    }));
}

export function hasNavigableAlbum(keys: TrackGroupKeys | undefined): boolean {
  return keys?.albumKnown ?? false;
}

export function hasNavigableArtist(keys: TrackGroupKeys | undefined): boolean {
  return keys?.albumArtistKnown ?? false;
}

export function navigationArtistKey(
  keys: TrackGroupKeys,
  browseMode: ArtistBrowseMode,
): string {
  if (browseMode === "performers") {
    return (
      keys.performers.find((performer) => performer.known)?.key ??
      keys.albumArtistKey
    );
  }
  return keys.albumArtistKey;
}

export function isAlbumInLibrary(
  keys: TrackGroupKeys | undefined,
  albumKeys: ReadonlySet<string>,
): boolean {
  return keys != null && keys.albumKnown && albumKeys.has(keys.albumKey);
}

/** Artist page key when the artist exists in the library; otherwise null. */
export function linkableArtistKey(
  keys: TrackGroupKeys | undefined,
  artistKeys: ReadonlySet<string>,
  browseMode: ArtistBrowseMode,
): string | null {
  if (keys == null || !hasNavigableArtist(keys)) return null;
  const key = navigationArtistKey(keys, browseMode);
  return artistKeys.has(key) ? key : null;
}
