import { useEffect, useReducer } from "react";
import { formatRelativeDate } from "@/lib/format/relativeDate";

const REFRESH_MS = 30 * 1000;

/** `formatRelativeDate`, kept current while mounted. Null without a date. */
export function useRelativeDate(
  whenMs: number | null | undefined,
): string | null {
  const [, refresh] = useReducer((count: number) => count + 1, 0);
  const hasDate = whenMs != null;

  useEffect(() => {
    if (!hasDate) return;
    const id = setInterval(refresh, REFRESH_MS);
    return () => clearInterval(id);
  }, [hasDate]);

  return hasDate ? formatRelativeDate(whenMs) : null;
}
