import { useReducedMotion } from "framer-motion";
import { useCallback, useEffect, useMemo, useRef } from "react";
import { IconSmartphone } from "@/components/icons";
import { useScene3d } from "@/hooks/useScene3d";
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
  const percentRef = useRef(syncPercent);
  const connectedRef = useRef(connected);

  // The device list reloads often, with equal shapes.
  const shapeKey = JSON.stringify(shape);
  const model = useMemo(
    () => deviceModel(JSON.parse(shapeKey) as DeviceShape | null),
    [shapeKey],
  );

  const { hostRef, sceneRef, failed } = useScene3d<DeviceScene>(
    useCallback(
      async (host, onLost) => {
        const { mountDeviceScene } = await import("./deviceScene");
        return mountDeviceScene(host, {
          model,
          accent,
          reduceMotion,
          syncPercent: percentRef.current,
          awake: connectedRef.current,
          onLost,
        });
      },
      [model, accent, reduceMotion],
    ),
  );

  useEffect(() => {
    percentRef.current = syncPercent;
    sceneRef.current?.setSyncPercent(syncPercent);
  }, [syncPercent, sceneRef]);

  useEffect(() => {
    connectedRef.current = connected;
    sceneRef.current?.setAwake(connected);
  }, [connected, sceneRef]);

  return (
    <div className="device-render" ref={hostRef}>
      {failed ? <IconSmartphone /> : null}
    </div>
  );
}
