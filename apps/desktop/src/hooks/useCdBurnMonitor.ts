import { listen } from "@tauri-apps/api/event";
import { useEffect } from "react";
import { restoreMainWindow } from "@/lib/skin/modeWindow/skinModeWindow";
import { useCdBurningAvailable } from "@/store/useCdBurningAvailableStore";
import { useCdBurnStore } from "@/store/useCdBurnStore";
import {
  CD_BURN_QUIT_HELD_EVENT,
  CD_BURN_STATE_EVENT,
  type CdBurnState,
} from "@/types/cdBurn";

/** Follows the burn job, and asks before Spiral quits on it. */
export function useCdBurnMonitor(): void {
  const available = useCdBurningAvailable();
  useEffect(() => {
    if (!available) return;
    const { receive, load, openQuitPrompt } = useCdBurnStore.getState();
    const listeners = Promise.all([
      listen<CdBurnState>(CD_BURN_STATE_EVENT, (event) =>
        receive(event.payload),
      ),
      listen(CD_BURN_QUIT_HELD_EVENT, () => {
        openQuitPrompt();
        // The question is in this window, which may be minimized or replaced by a skin.
        void restoreMainWindow();
      }),
    ]);
    listeners
      .then(load)
      .catch((error: unknown) =>
        console.error("Couldn't follow the CD burn:", error),
      );
    return () => {
      void listeners.then((stop) => stop.forEach((fn) => fn()));
    };
  }, [available]);
}
