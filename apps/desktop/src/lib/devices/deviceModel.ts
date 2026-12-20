import type { DeviceShape } from "@/types/libraryHost";

/** A generic device to draw, in millimetres. */
export interface DeviceModel {
  width: number;
  height: number;
  depth: number;
  /** The body's corner radius. */
  radius: number;
  screen: { width: number; height: number; radius: number };
  front: DeviceShape["front"];
}

/** A modern Android phone, for a device that hasn't said what it looks like. */
const UNKNOWN: DeviceShape = {
  kind: "phone",
  screen: [1080, 2400],
  front: "punch",
};

const PHONE = {
  diagonal: 156,
  depth: 8,
  radius: 12,
  bezelX: 2.4,
  bezelY: 2.4,
  screenRadius: 9.6,
  aspect: [0.4, 1.1],
};
const HOME_BUTTON_PHONE = {
  ...PHONE,
  diagonal: 120,
  radius: 10,
  bezelX: 3.2,
  bezelY: 17,
  screenRadius: 0,
};
const TABLET = {
  diagonal: 275,
  depth: 6.5,
  radius: 11,
  bezelX: 9,
  bezelY: 9,
  screenRadius: 5,
  aspect: [0.5, 1.6],
};
const HOME_BUTTON_TABLET = {
  ...TABLET,
  bezelY: 20,
  screenRadius: 0,
};

/**
 * The body to draw for what a device says it looks like. The screen's
 * proportions come from the device, so they're kept within what could be one.
 */
export function deviceModel(shape: DeviceShape | null): DeviceModel {
  const { kind, screen, front } = shape ?? UNKNOWN;
  const homeButton = front === "home_button";
  const body =
    kind === "tablet"
      ? homeButton
        ? HOME_BUTTON_TABLET
        : TABLET
      : homeButton
        ? HOME_BUTTON_PHONE
        : PHONE;
  const usable = screen[0] > 0 && screen[1] > 0 ? screen : UNKNOWN.screen;
  const aspect = Math.min(
    Math.max(usable[0] / usable[1], body.aspect[0]),
    body.aspect[1],
  );
  const height = body.diagonal / Math.hypot(aspect, 1);
  const width = height * aspect;
  return {
    width: width + 2 * body.bezelX,
    height: height + 2 * body.bezelY,
    depth: body.depth,
    radius: body.radius,
    screen: { width, height, radius: body.screenRadius },
    front,
  };
}
