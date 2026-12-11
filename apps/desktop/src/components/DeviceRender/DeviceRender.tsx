import { useReducedMotion } from "framer-motion";
import { useEffect, useMemo, useRef, useState } from "react";
import { IconSmartphone } from "@/components/icons";
import { useThemeAccent } from "@/hooks/useThemeAccent";
import { deviceModel } from "@/lib/devices/deviceModel";
import type { DeviceShape } from "@/types/libraryHost";
import type { DeviceScene } from "./deviceScene";
import "./DeviceRender.css";

/**
 * A generic 3D device in the theme's accent, in the proportions the device
 * reports, with its sync's progress on its screen. Dragging tilts it. Shows
 * an icon until it is drawn, and where WebGL isn't available.
 */
export function DeviceRender({
  shape,
  syncPercent,
}: {
  shape: DeviceShape | null;
  /** 0 to 100, or null when it isn't syncing. */
  syncPercent: number | null;
}) {
  const accent = useThemeAccent() ?? "#7b8cde";
  const reduceMotion = useReducedMotion() === true;
  const hostRef = useRef<HTMLDivElement>(null);
  const sceneRef = useRef<DeviceScene | null>(null);
  const percentRef = useRef(syncPercent);
  const [drawn, setDrawn] = useState(false);

  // The device list reloads often, with equal shapes.
  const shapeKey = JSON.stringify(shape);
  const model = useMemo(
    () => deviceModel(JSON.parse(shapeKey) as DeviceShape | null),
    [shapeKey],
  );

  useEffect(() => {
    percentRef.current = syncPercent;
    sceneRef.current?.setSyncPercent(syncPercent);
  }, [syncPercent]);

  useEffect(() => {
    const host = hostRef.current;
    if (!host || typeof WebGL2RenderingContext === "undefined") return;
    let cancelled = false;
    const drop = () => {
      sceneRef.current?.dispose();
      sceneRef.current = null;
      setDrawn(false);
    };
    // three.js is large, and only a device's page needs it.
    import("./deviceScene")
      .then(({ mountDeviceScene }) => {
        if (cancelled) return;
        sceneRef.current = mountDeviceScene(host, {
          model,
          accent,
          reduceMotion,
          syncPercent: percentRef.current,
          onLost: drop,
        });
        setDrawn(sceneRef.current != null);
      })
      .catch((error: unknown) => {
        console.error("Couldn't draw the device:", error);
      });
    return () => {
      cancelled = true;
      drop();
    };
  }, [model, accent, reduceMotion]);

  return (
    <div className="device-render" ref={hostRef}>
      {drawn ? null : <IconSmartphone />}
    </div>
  );
}
