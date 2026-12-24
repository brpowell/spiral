import { useEffect, useState } from "react";
import { checkCdBurner } from "@/lib/tauri";
import type { CdBurnerCheck, CdBurnError } from "@/types/cdBurn";

interface CdBurnerAnswer {
  check: CdBurnerCheck | null;
  error: CdBurnError | null;
}

const NO_ANSWER: CdBurnerAnswer = { check: null, error: null };

/**
 * What the drive can do with the blank disc in it: null `check` and `error`
 * until it has answered. `disc` is anything that is new for each disc.
 */
export function useCdBurnerCheck(
  driveId: string,
  disc: object | null,
): CdBurnerAnswer {
  const [answer, setAnswer] = useState<
    CdBurnerAnswer & { disc: object | null }
  >({ ...NO_ANSWER, disc: null });

  useEffect(() => {
    if (!disc) return;
    let stale = false;
    checkCdBurner(driveId)
      .then((check) => {
        if (!stale) setAnswer({ check, error: null, disc });
      })
      .catch((error: CdBurnError) => {
        if (!stale) setAnswer({ check: null, error, disc });
      });
    return () => {
      stale = true;
    };
  }, [driveId, disc]);

  // An answer about an earlier disc says nothing about this one.
  return disc != null && answer.disc === disc ? answer : NO_ANSWER;
}
