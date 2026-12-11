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
 * reports, with its sync's progress on its screen. It goes dark
 * while the device isn't connected. Dragging spins it round, and it swings
 * back to rest when let go. Shows an icon
 * where WebGL isn't available.
 */
export function DeviceRender({
  shape,
  syncPercent,
  connected,
}: {
  shape: DeviceShape | null;
  /** 0 to 100, or null when it isn't syncing. */
  syncPercent: number | null;
  connected: boolean;
}) {
  const accent = useThemeAccent() ?? "#7b8cde";
  const reduceMotion = useReducedMotion() === true;
  const hostRef = useRef<HTMLDivElement>(null);
  const sceneRef = useRef<DeviceScene | null>(null);
  const percentRef = useRef(syncPercent);
  const connectedRef = useRef(connected);
  const [failed, setFailed] = useState(
    () => typeof WebGL2RenderingContext === "undefined",
  );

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
    connectedRef.current = connected;
    sceneRef.current?.setAwake(connected);
  }, [connected]);

  useEffect(() => {
    const host = hostRef.current;
    if (!host || typeof WebGL2RenderingContext === "undefined") return;
    setFailed(false);
    let cancelled = false;
    const drop = () => {
      sceneRef.current?.dispose();
      sceneRef.current = null;
    };
    const fail = () => {
      drop();
      setFailed(true);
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
          awake: connectedRef.current,
          onLost: fail,
        });
        if (!sceneRef.current) fail();
      })
      .catch((error: unknown) => {
        console.error("Couldn't draw the device:", error);
        if (!cancelled) fail();
      });
    return () => {
      cancelled = true;
      drop();
    };
  }, [model, accent, reduceMotion]);

  return (
    <div className="device-render" ref={hostRef}>
      {failed ? <IconSmartphone /> : null}
    </div>
  );
}
