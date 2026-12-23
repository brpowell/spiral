import { useEffect, useRef } from "react";
import { isBurnActive, useCdBurnStore } from "@/store/useCdBurnStore";
import { useCdStore } from "@/store/useCdStore";
import { useNavigationStore } from "@/store/useNavigationStore";

/**
 * Subscribe to drive changes and close the CD view if the active disc is
 * ejected, unless the view shows a burn: a test burn can push the disc out.
 */
export function useCdMonitor(): void {
  const init = useCdStore((s) => s.init);
  const drives = useCdStore((s) => s.drives);
  const cdDriveId = useNavigationStore((s) => s.cdDriveId);
  const closeCdDrive = useNavigationStore((s) => s.closeCdDrive);
  const burning = useCdBurnStore(
    (s) => isBurnActive(s.burn) && s.burn?.driveId === cdDriveId,
  );
  const burned = useCdBurnStore((s) => s.completed?.burn.driveId === cdDriveId);
  /** The open page's drive, once it was listed since any burn in it. */
  const listedRef = useRef<string | null>(null);

  useEffect(() => {
    let unlisten: (() => void) | undefined;

    void init().then((fn) => {
      unlisten = fn;
    });

    return () => {
      unlisten?.();
    };
  }, [init]);

  useEffect(() => {
    if (cdDriveId == null) return;
    if (drives.some((drive) => drive.id === cdDriveId)) {
      listedRef.current = cdDriveId;
      return;
    }
    if (burning) {
      listedRef.current = null;
      return;
    }
    // A quick burn can be done before its drive is listed again.
    if (burned && listedRef.current !== cdDriveId) return;
    // Store already verified eject before removing the drive from the list.
    closeCdDrive();
  }, [cdDriveId, closeCdDrive, drives, burning, burned]);
}
