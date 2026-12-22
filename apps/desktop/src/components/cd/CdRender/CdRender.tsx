import { useReducedMotion } from "framer-motion";
import { useCallback, useEffect, useRef, type ReactNode } from "react";
import { useScene3d } from "@/hooks/useScene3d";
import { useThemeAccent } from "@/hooks/useThemeAccent";
import { burnNeedsAttention, discWritten } from "@/lib/cd/cdBurnText";
import { discCapacity } from "@/lib/cd/cdDiscState";
import { t } from "@/lib/i18n/i18n";
import type { CdBurnState } from "@/types/cdBurn";
import type { CdPrint, CdScene } from "./cdScene";

function discPrint(sectors: number | null, rewritable: boolean): CdPrint {
  return {
    type: rewritable
      ? t("library:cd.blank.rewritable")
      : t("library:cd.blank.recordable"),
    capacity:
      sectors == null
        ? null
        : t("library:cd.blank.capacity", { ...discCapacity(sectors) }),
  };
}

/**
 * A 3D blank CD, with its type and size printed on it. While it burns it
 * spins, and the theme's accent spreads from the middle as far as the laser
 * has got. Once it's burned it whirls round. Dragging turns it, and it swings back when let go. Shows `fallback`
 * where WebGL isn't available.
 */
export function CdRender({
  burn,
  capacitySectors,
  rewritable,
  className,
  fallback,
}: {
  /** The burn that's writing it, or just did. */
  burn: CdBurnState | null;
  /** Null while unknown, as it is once the disc is being written. */
  capacitySectors: number | null;
  rewritable: boolean;
  className?: string;
  fallback: ReactNode;
}) {
  const accent = useThemeAccent() ?? "#7b8cde";
  const reduceMotion = useReducedMotion() === true;
  const spinning = burn?.status === "running";
  const written = burn ? discWritten(burn) : 0;
  const done = burn?.status === "finished" && !burnNeedsAttention(burn);
  const stateRef = useRef({ spinning, written, done });
  const printRef = useRef(discPrint(capacitySectors, rewritable));
  const burning = burn != null;

  const { hostRef, sceneRef, failed } = useScene3d<CdScene>(
    useCallback(
      async (host, onLost) => {
        const { mountCdScene } = await import("./cdScene");
        return mountCdScene(host, {
          accent,
          reduceMotion,
          print: printRef.current,
          state: stateRef.current,
          onLost,
        });
      },
      [accent, reduceMotion],
    ),
  );

  useEffect(() => {
    stateRef.current = { spinning, written, done };
    sceneRef.current?.update(stateRef.current);
  }, [spinning, written, done, sceneRef]);

  useEffect(() => {
    // The disc doesn't change under a burn: keep what it said.
    if (burning && capacitySectors == null) return;
    printRef.current = discPrint(capacitySectors, rewritable);
    sceneRef.current?.setPrint(printRef.current);
  }, [burning, capacitySectors, rewritable, sceneRef]);

  if (failed) return fallback;
  return <div className={className} ref={hostRef} aria-hidden />;
}
