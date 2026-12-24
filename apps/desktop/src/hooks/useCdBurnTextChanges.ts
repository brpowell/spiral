import { useEffect, useMemo, useState } from "react";
import { useDebouncedValue } from "@/hooks/useDebouncedValue";
import { burnDiscText } from "@/lib/cd/burnList";
import { previewCdBurnText } from "@/lib/tauri";
import { useCdBurnListStore } from "@/store/useCdBurnListStore";
import type { CdBurnTextChange } from "@/types/cdBurn";

const NONE: CdBurnTextChange[] = [];

/** Which names of the burn list can't go on a CD the way they are. */
export function useCdBurnTextChanges(enabled: boolean): CdBurnTextChange[] {
  const groups = useCdBurnListStore((s) => s.groups);
  const discTitle = useCdBurnListStore((s) => s.discTitle);
  const discPerformer = useCdBurnListStore((s) => s.discPerformer);
  const text = useDebouncedValue(
    useMemo(
      () => burnDiscText({ groups, discTitle, discPerformer }),
      [groups, discTitle, discPerformer],
    ),
    200,
  );
  const [changes, setChanges] = useState(NONE);

  useEffect(() => {
    if (!enabled || text.tracks.length === 0) return;
    let stale = false;
    previewCdBurnText(text)
      .then((next) => {
        if (!stale) setChanges(next);
      })
      .catch((error: unknown) => {
        // The burn itself reports text it can't write.
        console.error("Couldn't check the CD-Text:", error);
        if (!stale) setChanges(NONE);
      });
    return () => {
      stale = true;
    };
  }, [enabled, text]);

  return enabled && text.tracks.length > 0 ? changes : NONE;
}
