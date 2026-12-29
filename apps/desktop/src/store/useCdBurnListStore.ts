import { create } from "zustand";
import { createJSONStorage, persist } from "zustand/middleware";
import {
  burnGroupFromSource,
  burnGroupsFromTracks,
  moveBurnTrack,
  removeBurnTrack,
  updateBurnTrack,
  type BurnDropTarget,
  type BurnGroup,
  type BurnGroupSource,
} from "@/lib/cd/burnList";
import { showCdAddedToast } from "@/lib/cd/cdAddedToast";
import type { Track } from "@/types/track";

/** localStorage key; the list belongs to this user, not to a drive or disc. */
export const CD_BURN_LIST_STORAGE_KEY = "spiral:cdBurnList";

interface CdBurnListState {
  groups: BurnGroup[];
  /** Disc CD-Text title for this burn; null uses the first group's album. */
  discTitle: string | null;
  /** Disc CD-Text performer for this burn; null uses the first group's artist. */
  discPerformer: string | null;

  /** Add an album or playlist as one gapless group, in its own order. */
  addGroup: (source: BurnGroupSource) => void;
  /** Add tracks one group each. */
  addTracks: (tracks: Track[]) => void;
  removeTracks: (entryIds: readonly string[]) => void;
  moveTrack: (entryId: string, target: BurnDropTarget) => void;
  setTrackCdText: (
    entryId: string,
    patch: { cdTextTitle?: string | null; cdTextPerformer?: string | null },
  ) => void;
  setDiscCdText: (patch: {
    discTitle?: string | null;
    discPerformer?: string | null;
  }) => void;
  clear: () => void;
}

const EMPTY = { groups: [], discTitle: null, discPerformer: null };

export const useCdBurnListStore = create<CdBurnListState>()(
  persist(
    (set) => ({
      ...EMPTY,

      addGroup: (source) => {
        const group = burnGroupFromSource(source);
        if (!group) return;
        set((state) => ({ groups: [...state.groups, group] }));
        showCdAddedToast(source.tracks);
      },

      addTracks: (tracks) => {
        if (tracks.length === 0) return;
        set((state) => ({
          groups: [...state.groups, ...burnGroupsFromTracks(tracks)],
        }));
        showCdAddedToast(tracks);
      },

      removeTracks: (entryIds) =>
        set((state) => ({
          groups: entryIds.reduce(removeBurnTrack, state.groups),
        })),

      moveTrack: (entryId, target) =>
        set((state) => ({
          groups: moveBurnTrack(state.groups, entryId, target),
        })),

      setTrackCdText: (entryId, patch) =>
        set((state) => ({
          groups: updateBurnTrack(state.groups, entryId, patch),
        })),

      setDiscCdText: (patch) => set(patch),

      clear: () => set(EMPTY),
    }),
    {
      name: CD_BURN_LIST_STORAGE_KEY,
      version: 1,
      storage: createJSONStorage(() => localStorage),
      partialize: (state) => ({
        groups: state.groups,
        discTitle: state.discTitle,
        discPerformer: state.discPerformer,
      }),
    },
  ),
);
