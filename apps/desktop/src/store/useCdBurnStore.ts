import { create } from "zustand";
import { burnDiscText, type BurnGroup } from "@/lib/cd/burnList";
import { burnNeedsAttention } from "@/lib/cd/cdBurnText";
import { showCdBurnToast } from "@/lib/cd/cdBurnToast";
import { t } from "@/lib/i18n/i18n";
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

/** A burn that finished while its page was open, and what it burned. */
export interface CompletedCdBurn {
  burn: CdBurnState;
  groups: BurnGroup[];
}

interface CdBurnStoreState {
  /**
   * The burn that is running, or the last one. The backend owns it; the burn
   * screen, the toast and the dialogs all read this copy.
   */
  burn: CdBurnState | null;
  /** The page shows it until the user leaves; then the disc is like any other. */
  completed: CompletedCdBurn | null;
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
  /** The page of this drive was left. */
  clearCompleted: (driveId: string) => void;
  openQuitPrompt: () => void;
  resolveQuitPrompt: (quit: boolean) => Promise<void>;
  /** Opens the page of the drive that is burning, or just burned. */
  show: () => void;
}

export function isBurnActive(burn: CdBurnState | null): boolean {
  return burn?.status === "running" || burn?.status === "needsDisc";
}

/** Whether the burn list has to stay as it is, whichever drive burns it. */
export function useCdBurnListLocked(): boolean {
  return useCdBurnStore((s) => s.starting || isBurnActive(s.burn));
}

function isBurnError(error: unknown): error is CdBurnError {
  return typeof error === "object" && error != null && "code" in error;
}

export const useCdBurnStore = create<CdBurnStoreState>((set, get) => ({
  burn: null,
  completed: null,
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
      if (burn) get().clearCompleted(burn.driveId);
      showCdBurnToast();
      if (!burn?.cancelSpoilsDisc || !burn.canCancel || burn.cancelling) {
        // The question no longer fits.
        set({ cancelPromptOpen: false });
      }
      return;
    }
    // Only as it happens, so a finished burn read back later can't take a list
    // made since.
    if (
      burn?.status === "finished" &&
      before?.id === burn.id &&
      isBurnActive(before)
    ) {
      const list = useCdBurnListStore.getState();
      if (useNavigationStore.getState().cdDriveId === burn.driveId) {
        set({ completed: { burn, groups: list.groups } });
      }
      // Burned as planned: the list is done with.
      if (!burnNeedsAttention(burn)) list.clear();
    }
    const { quitting } = get();
    set({ cancelPromptOpen: false, quitPromptOpen: false, quitting: false });
    // A disc that didn't work out is worth staying for: quitting would hide it.
    const wentWrong =
      burn?.status === "failed" || (burn != null && burnNeedsAttention(burn));
    if (quitting && !wentWrong) void quitApplication();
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
        shutdownReason: t("dialogs:cdBurnShutdown.reason"),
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

  clearCompleted: (driveId) => {
    if (get().completed?.burn.driveId === driveId) set({ completed: null });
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
