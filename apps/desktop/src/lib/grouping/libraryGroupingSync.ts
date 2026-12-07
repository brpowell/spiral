import { i18n } from "@/lib/i18n/i18n";
import { useLibraryGroupingStore } from "@/store/useLibraryGroupingStore";
import { usePlayerStore } from "@/store/usePlayerStore";

/**
 * Keep the albums and artists in step with the library: re-join on every
 * library change, re-group in Rust when tags change, and re-translate the
 * unknown placeholders when the language changes. Returns a stop function.
 */
export function startLibraryGroupingSync(): () => void {
  const grouping = useLibraryGroupingStore.getState();
  grouping.setLibrary(usePlayerStore.getState().library);
  const stopLibrary = usePlayerStore.subscribe((state, previous) => {
    if (state.library !== previous.library) {
      useLibraryGroupingStore.getState().setLibrary(state.library);
    }
  });
  const onLanguage = () => useLibraryGroupingStore.getState().rebuild();
  i18n.on("languageChanged", onLanguage);
  return () => {
    stopLibrary();
    i18n.off("languageChanged", onLanguage);
  };
}
