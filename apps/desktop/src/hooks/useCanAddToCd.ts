import { isBlankDisc } from "@/lib/cd/cdDiscState";
import { isBurnActive, useCdBurnStore } from "@/store/useCdBurnStore";
import { useCdStore } from "@/store/useCdStore";

/**
 * Whether to offer Add to CD: a blank disc is in a drive, ready to burn. Not
 * while a burn runs, since the list being burned can't change.
 */
export function useCanAddToCd(): boolean {
  const blankInserted = useCdStore((s) =>
    s.drives.some((drive) => isBlankDisc(s.discsByDriveId[drive.id])),
  );
  const burning = useCdBurnStore((s) => isBurnActive(s.burn));
  return blankInserted && !burning;
}
