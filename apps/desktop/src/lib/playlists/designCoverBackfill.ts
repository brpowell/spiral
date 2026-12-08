import {
  getPlaylistsMissingDesignCover,
  storePlaylistDesignCover,
} from "@/lib/tauri";
import { usePlaylistStore } from "@/store/usePlaylistStore";
import {
  DESIGN_COVER_RENDER_VERSION,
  renderDesignCover,
} from "./designCoverImage";

/** Wait after startup so the backfill does not compete with the first paint. */
const START_DELAY_MS = 3000;

let running: Promise<number> | null = null;

/**
 * Give each design-mode playlist a current cover image, for sync clients:
 * one with none yet, a damaged one, or one drawn by an older
 * `DESIGN_COVER_RENDER_VERSION`. The host's list of what needs rendering is
 * the only state, so a run that stops part way resumes on the next, and a
 * playlist already done is never redone. The playlist open in the editor is
 * left for its save (or the next run), so a render can't land on a crop the
 * editor baked to the same file name. Returns how many covers were stored.
 */
export function backfillDesignCovers(
  shouldStop: () => boolean = () => false,
): Promise<number> {
  running ??= (async () => {
    let stored = 0;
    try {
      const jobs = await getPlaylistsMissingDesignCover(
        DESIGN_COVER_RENDER_VERSION,
      );
      for (const { id, ...drawn } of jobs) {
        if (shouldStop()) break;
        try {
          const render = await renderDesignCover(drawn);
          if (isBeingEdited(id)) continue;
          if (await storePlaylistDesignCover(id, drawn, render)) {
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

function isBeingEdited(id: string): boolean {
  return usePlaylistStore.getState().editingPlaylistId === id;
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
