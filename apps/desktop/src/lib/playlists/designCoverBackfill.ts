import {
  getPlaylistsMissingDesignCover,
  storePlaylistDesignCover,
} from "@/lib/tauri";
import { renderDesignCoverPng } from "./designCoverImage";

/** Wait after startup so the backfill does not compete with the first paint. */
const START_DELAY_MS = 3000;

let running: Promise<number> | null = null;

/**
 * Give each design-mode playlist with no cover image one, for sync clients.
 * The host's list of what is missing is the only state, so a run that stops
 * part way resumes on the next, and a playlist already done is never redone.
 * Returns how many covers were stored.
 */
export function backfillDesignCovers(
  shouldStop: () => boolean = () => false,
): Promise<number> {
  running ??= (async () => {
    let stored = 0;
    try {
      const missing = await getPlaylistsMissingDesignCover();
      for (const playlist of missing) {
        if (shouldStop()) break;
        const drawn = {
          coverBackground: playlist.coverBackground,
          coverBackgroundEnd: playlist.coverBackgroundEnd,
          coverIcon: playlist.coverIcon,
        };
        try {
          const png = await renderDesignCoverPng(drawn);
          if (await storePlaylistDesignCover(playlist.id, drawn, png)) {
            stored += 1;
          }
        } catch (err) {
          console.warn("[playlists] design cover backfill failed", err);
        }
      }
    } catch (err) {
      console.warn("[playlists] design cover backfill failed", err);
    } finally {
      running = null;
    }
    return stored;
  })();
  return running;
}

/** Run the backfill once the UI is up. Returns a cancel for effect cleanup. */
export function scheduleDesignCoverBackfill(): () => void {
  let stopped = false;
  const timer = setTimeout(() => {
    void backfillDesignCovers(() => stopped);
  }, START_DELAY_MS);
  return () => {
    stopped = true;
    clearTimeout(timer);
  };
}
