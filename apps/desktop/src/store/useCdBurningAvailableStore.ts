import { useEffect } from "react";
import { create } from "zustand";
import { getCdBurningAvailable } from "@/lib/tauri";

/**
 * Whether this build ships CD burning, as the backend decides (a build made
 * with `SPIRAL_ENABLE_CD_BURNING`). Like the devices gate, there is no
 * frontend flag for it, so the UI never shows what the backend refuses.
 */
interface CdBurningAvailableState {
  /** False until the backend says otherwise, so a release never flashes it. */
  available: boolean;
}

export const useCdBurningAvailableStore = create<CdBurningAvailableState>(
  () => ({ available: false }),
);

let loading: Promise<void> | null = null;

/** Asks the backend once; the answer is fixed for the build. */
export function loadCdBurningAvailable(): Promise<void> {
  loading ??= getCdBurningAvailable()
    .then((available) => useCdBurningAvailableStore.setState({ available }))
    .catch((error: unknown) => {
      // Let a later call ask again.
      loading = null;
      console.error("Couldn't check whether CD burning is available:", error);
    });
  return loading;
}

/** Whether to show anything about burning CDs. Loads the answer on first use. */
export function useCdBurningAvailable(): boolean {
  useEffect(() => {
    void loadCdBurningAvailable();
  }, []);
  return useCdBurningAvailableStore((state) => state.available);
}

/** For tests: set the answer without asking the backend. */
export function setCdBurningAvailableForTests(available: boolean) {
  loading = Promise.resolve();
  useCdBurningAvailableStore.setState({ available });
}

/** For tests: forget the answer. */
export function resetCdBurningAvailableForTests() {
  loading = null;
  useCdBurningAvailableStore.setState({ available: false });
}
