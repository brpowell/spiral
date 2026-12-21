import type { NavView } from "@/store/useNavigationStore";
import type { PlaylistId } from "@/types/playlist";

export interface MainContentNav {
  view: NavView;
  albumKey: string | null;
  artistKey: string | null;
  genreKey: string | null;
  playlistId: PlaylistId | null;
  cdDriveId: string | null;
  deviceId: string | null;
  cdBurnOpen: boolean;
}

/**
 * Which page the main area shows, as a key: a new key animates the page in
 * and scrolls to the top. A detail page wins over the sidebar view it was
 * opened from, in the order `MainContent` picks its view.
 */
export function mainContentKey(nav: MainContentNav): string {
  if (nav.cdBurnOpen) return "cd-burn";
  if (nav.deviceId != null) return `device-${nav.deviceId}`;
  if (nav.cdDriveId != null) return `cd-${nav.cdDriveId}`;
  if (nav.playlistId != null) return `playlist-${nav.playlistId}`;
  if (nav.albumKey != null) return `album-${nav.albumKey}`;
  if (nav.artistKey != null) return `artist-${nav.artistKey}`;
  if (nav.view === "genres" && nav.genreKey != null) {
    return `genre-${nav.genreKey}`;
  }
  return nav.view;
}
