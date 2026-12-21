import { isBlankDisc } from "@/lib/cd/cdDiscState";
import { useCdBurningAvailable } from "@/store/useCdBurningAvailableStore";
import { isBurnActive, useCdBurnStore } from "@/store/useCdBurnStore";
import { useCdStore } from "@/store/useCdStore";

/**
 * Whether to offer Add to CD: a blank disc is in a drive, ready to burn. Not
 * while a burn runs, since the list being burned can't change.
 */
export function useCanAddToCd(): boolean {
  const available = useCdBurningAvailable();
  const blankInserted = useCdStore((s) =>
    s.drives.some((drive) => isBlankDisc(s.discsByDriveId[drive.id])),
  );
  const burning = useCdBurnStore((s) => isBurnActive(s.burn));
  return available && blankInserted && !burning;
}
