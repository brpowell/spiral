import { useReducedMotion } from "framer-motion";
import { useCallback, useEffect, useRef, type ReactNode } from "react";
import { useScene3d } from "@/hooks/useScene3d";
import { useThemeAccent } from "@/hooks/useThemeAccent";
import { discWritten } from "@/lib/cd/cdBurnText";
import type { CdBurnState } from "@/types/cdBurn";
import type { CdScene } from "./cdScene";

/**
 * A 3D blank CD-R. While it burns it spins, and the theme's accent spreads
 * from the middle as far as the laser has got. Dragging turns it, and it
 * swings back when let go. Shows `fallback` where WebGL isn't available.
 */
export function CdRender({
  burn,
  className,
  fallback,
}: {
  /** The burn that's writing it, if any. */
  burn: CdBurnState | null;
  className?: string;
  fallback: ReactNode;
}) {
  const accent = useThemeAccent() ?? "#7b8cde";
  const reduceMotion = useReducedMotion() === true;
  const spinning = burn != null && burn.status !== "needsDisc";
  const written = burn ? discWritten(burn) : 0;
  const stateRef = useRef({ spinning, written });

  const { hostRef, sceneRef, failed } = useScene3d<CdScene>(
    useCallback(
      async (host, onLost) => {
        const { mountCdScene } = await import("./cdScene");
        return mountCdScene(host, {
          accent,
          reduceMotion,
          state: stateRef.current,
          onLost,
        });
      },
      [accent, reduceMotion],
    ),
  );

  useEffect(() => {
    stateRef.current = { spinning, written };
    sceneRef.current?.update(stateRef.current);
  }, [spinning, written, sceneRef]);

  if (failed) return fallback;
  return <div className={className} ref={hostRef} aria-hidden />;
}
