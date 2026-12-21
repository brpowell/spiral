import { create } from "zustand";
import { burnDiscText } from "@/lib/cd/burnList";
import { burnNeedsAttention } from "@/lib/cd/cdBurnText";
import { showCdBurnToast } from "@/lib/cd/cdBurnToast";
import { quitApplication } from "@/lib/skin/modeWindow/skinModeWindow";
import { cdBurnFailedPayload } from "@/lib/toast/toastPayloads";
import {
  cancelCdBurn,
  continueCdBurn,
  dismissCdBurn,
  getCdBurnState,
  quitCdBurn,
  startCdBurn,
} from "@/lib/tauri";
import { useBackgroundTasksStore } from "@/store/useBackgroundTasksStore";
import { useCdBurnListStore } from "@/store/useCdBurnListStore";
import { useNavigationStore } from "@/store/useNavigationStore";
import { usePlayerStore } from "@/store/usePlayerStore";
import type { CdBurnError, CdBurnState } from "@/types/cdBurn";

/** How to burn. Kept until Spiral quits. */
export interface CdBurnOptions {
  testFirst: boolean;
  /** Off unless asked for: it takes about as long as the burn. */
  verifyAudio: boolean;
  /** One of the drive's speeds; null is its maximum. */
  speed: number | null;
}

interface CdBurnStoreState {
  /**
   * The burn that is running, or the last one. The backend owns it; the burn
   * screen, the toast and the dialogs all read this copy.
   */
  burn: CdBurnState | null;
  options: CdBurnOptions;
  /** Between pressing Burn and the backend's answer. */
  starting: boolean;
  /** Asking whether to ruin the disc by cancelling. */
  cancelPromptOpen: boolean;
  /** Asking whether to quit in the middle of a burn. */
  quitPromptOpen: boolean;
  /** The user agreed to quit; waiting for the drive to stop. */
  quitting: boolean;

  setOptions: (options: Partial<CdBurnOptions>) => void;
  /** Pick up a burn that was running before this page was loaded. */
  load: () => Promise<void>;
  receive: (burn: CdBurnState | null) => void;
  start: (
    driveId: string,
    allowed: { testBurn: boolean; speeds: number[] },
  ) => Promise<void>;
  /** Cancels at once, or asks first if that would ruin the disc. */
  requestCancel: () => void;
  resolveCancelPrompt: (cancel: boolean) => Promise<void>;
  continueWithDisc: () => Promise<void>;
  dismiss: () => Promise<void>;
  openQuitPrompt: () => void;
  resolveQuitPrompt: (quit: boolean) => Promise<void>;
  /** Opens the page of the drive that is burning, or just burned. */
  show: () => void;
}

export function isBurnActive(burn: CdBurnState | null): boolean {
  return burn?.status === "running" || burn?.status === "needsDisc";
}

function isBurnError(error: unknown): error is CdBurnError {
  return typeof error === "object" && error != null && "code" in error;
}

export const useCdBurnStore = create<CdBurnStoreState>((set, get) => ({
  burn: null,
  options: { testFirst: false, verifyAudio: false, speed: null },
  starting: false,
  cancelPromptOpen: false,
  quitPromptOpen: false,
  quitting: false,

  setOptions: (options) =>
    set((state) => ({ options: { ...state.options, ...options } })),

  load: async () => {
    const burn = await getCdBurnState();
    // An event that came in meanwhile is newer.
    if (get().burn == null) get().receive(burn);
  },

  receive: (burn) => {
    const before = get().burn;
    set({ burn });
    // The drive can get a new id while it works: stay on its page.
    const nav = useNavigationStore.getState();
    if (
      burn != null &&
      before?.id === burn.id &&
      before.driveId !== burn.driveId &&
      nav.cdDriveId === before.driveId
    ) {
      nav.openCdDrive(burn.driveId);
    }
    if (isBurnActive(burn)) {
      showCdBurnToast();
      if (!burn?.cancelSpoilsDisc || !burn.canCancel || burn.cancelling) {
        // The question no longer fits.
        set({ cancelPromptOpen: false });
      }
      return;
    }
    // Burned as planned: the list is done with. Only as it happens, so a
    // finished burn read back later can't take a list made since.
    if (
      burn?.status === "finished" &&
      before?.id === burn.id &&
      isBurnActive(before) &&
      !burnNeedsAttention(burn)
    ) {
      useCdBurnListStore.getState().clear();
    }
    const { quitting } = get();
    set({ cancelPromptOpen: false, quitPromptOpen: false, quitting: false });
    if (quitting) void quitApplication();
  },

  start: async (driveId, allowed) => {
    if (get().starting) return;
    const list = useCdBurnListStore.getState();
    const { options } = get();
    // Files can have moved since they were put on the list.
    const library = new Map(
      usePlayerStore.getState().library.map((track) => [track.id, track]),
    );
    set({ starting: true });
    try {
      const burn = await startCdBurn({
        driveId,
        text: burnDiscText(list),
        groups: list.groups.map((group) =>
          group.tracks.map((track) => ({
            path: library.get(track.trackId)?.filePath ?? track.filePath,
            durationSeconds: track.durationSeconds,
          })),
        ),
        testFirst: options.testFirst && allowed.testBurn,
        verifyAudio: options.verifyAudio,
        speed:
          options.speed != null && allowed.speeds.includes(options.speed)
            ? options.speed
            : null,
      });
      // The job reports from its own thread, and may have got here first.
      // The page it was started from shows it.
      if (get().burn?.id !== burn.id) get().receive(burn);
    } catch (error) {
      useBackgroundTasksStore
        .getState()
        .showErrorToast(
          cdBurnFailedPayload(isBurnError(error) ? error : null, {}),
        );
    } finally {
      set({ starting: false });
    }
  },

  requestCancel: () => {
    const { burn } = get();
    if (!burn || !isBurnActive(burn) || !burn.canCancel || burn.cancelling) {
      return;
    }
    if (burn.cancelSpoilsDisc) set({ cancelPromptOpen: true });
    else void cancelCdBurn();
  },

  resolveCancelPrompt: async (cancel) => {
    set({ cancelPromptOpen: false });
    if (cancel) await cancelCdBurn();
  },

  continueWithDisc: () => continueCdBurn(),

  dismiss: async () => {
    if (isBurnActive(get().burn)) return;
    set({ burn: null });
    await dismissCdBurn();
  },

  openQuitPrompt: () => {
    if (isBurnActive(get().burn)) set({ quitPromptOpen: true });
  },

  show: () => {
    const { burn } = get();
    if (burn) useNavigationStore.getState().openCdDrive(burn.driveId);
  },

  resolveQuitPrompt: async (quit) => {
    if (!quit) {
      set({ quitPromptOpen: false });
      return;
    }
    set({ quitting: true, cancelPromptOpen: false });
    // If it's too late to stop, the disc is finished but not checked.
    await quitCdBurn();
  },
}));
