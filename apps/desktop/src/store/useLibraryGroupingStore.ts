import { create } from "zustand";
import {
  buildLibraryGroups,
  EMPTY_LIBRARY_GROUPS,
  type LibraryGroups,
} from "@/lib/grouping/libraryGroups";
import { getLibraryGrouping } from "@/lib/tauri";
import type { LibraryGroupingPayload } from "@/types/grouping";
import type { Track } from "@/types/track";

/** Coalesces bursts of library changes (an import, a bulk edit). */
const REFRESH_DELAY_MS = 50;

interface LibraryGroupingState {
  /** The last grouping Rust returned. */
  payload: LibraryGroupingPayload | null;
  /** {@link payload} joined with {@link library}. */
  groups: LibraryGroups;
  /** The library tracks the groups hold. */
  library: Track[];
  /**
   * The groups reflect the library's current tags: no re-group is pending.
   * Until then a key that is missing may only be new, so don't treat it as
   * gone (don't close its page).
   */
  settled: boolean;
  /** The library changed: re-join it now, and re-group when tags changed. */
  setLibrary: (library: Track[]) => void;
  /** Re-group the library now. Resolves once the newest grouping is in. */
  refresh: () => Promise<void>;
  /** Re-join without re-grouping (the UI language changed). */
  rebuild: () => void;
}

/** True when a change could move a track to another album or artist, or change art. */
export function groupingInputsChanged(prev: Track[], next: Track[]): boolean {
  if (prev.length !== next.length) return true;
  for (let i = 0; i < next.length; i++) {
    const a = prev[i];
    const b = next[i];
    if (a === b) continue;
    if (
      a.id !== b.id ||
      a.title !== b.title ||
      a.artist !== b.artist ||
      a.album !== b.album ||
      a.albumArtist !== b.albumArtist ||
      a.discNumber !== b.discNumber ||
      a.trackNumber !== b.trackNumber ||
      a.year !== b.year ||
      a.artPath !== b.artPath
    ) {
      return true;
    }
  }
  return false;
}

let generation = 0;
let inFlight = 0;
let timer: ReturnType<typeof setTimeout> | null = null;

function isSettled(payload: LibraryGroupingPayload | null, library: Track[]) {
  return (
    timer == null && inFlight === 0 && (payload != null || library.length === 0)
  );
}

export const useLibraryGroupingStore = create<LibraryGroupingState>(
  (set, get) => ({
    payload: null,
    groups: EMPTY_LIBRARY_GROUPS,
    library: [],
    settled: true,

    setLibrary: (library) => {
      const previous = get().library;
      if (library === previous) return;
      const groups = buildLibraryGroups(get().payload, library);
      if (groupingInputsChanged(previous, library)) {
        if (timer != null) clearTimeout(timer);
        timer = setTimeout(() => {
          timer = null;
          void get().refresh();
        }, REFRESH_DELAY_MS);
      }
      set({ library, groups, settled: isSettled(get().payload, library) });
    },

    refresh: async () => {
      const mine = ++generation;
      inFlight += 1;
      let payload: LibraryGroupingPayload | null = null;
      try {
        payload = await getLibraryGrouping();
      } catch (err) {
        console.error("get_library_grouping failed", err);
      } finally {
        inFlight -= 1;
      }
      // A newer request started meanwhile: its answer wins.
      if (mine !== generation) return;
      const next = payload ?? get().payload;
      set({
        payload: next,
        groups: buildLibraryGroups(next, get().library),
        // A failed grouping still settles, so pages for missing keys close.
        settled: isSettled(next, get().library) || payload == null,
      });
    },

    rebuild: () =>
      set({ groups: buildLibraryGroups(get().payload, get().library) }),
  }),
);

/** The library's albums and artists. */
export function useLibraryGroups(): LibraryGroups {
  return useLibraryGroupingStore((s) => s.groups);
}

/** Whether the groups reflect the library's current tags. */
export function useLibraryGroupingSettled(): boolean {
  return useLibraryGroupingStore((s) => s.settled);
}

/** The current groups, outside React. */
export function libraryGroups(): LibraryGroups {
  return useLibraryGroupingStore.getState().groups;
}
