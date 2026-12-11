import { describe, expect, it } from "vitest";
import type { DeviceShape } from "@/types/libraryHost";
import { deviceModel } from "./deviceModel";

const phone: DeviceShape = {
  kind: "phone",
  screen: [1206, 2622],
  front: "pill",
};
const aspect = (shape: DeviceShape | null) => {
  const { screen } = deviceModel(shape);
  return screen.width / screen.height;
};

describe("deviceModel", () => {
  it("draws a generic phone for a device that hasn't said", () => {
    expect(aspect(null)).toBeCloseTo(0.45);
    expect(deviceModel(null).front).toBe("punch");
  });

  it("keeps the screen's proportions", () => {
    expect(aspect(phone)).toBeCloseTo(1206 / 2622);
    expect(
      aspect({ ...phone, kind: "tablet", screen: [1640, 2360] }),
    ).toBeCloseTo(1640 / 2360);
  });

  it("gives a home button thick borders above and below", () => {
    const { height, width, screen } = deviceModel({
      ...phone,
      screen: [750, 1334],
      front: "home_button",
    });
    expect(height - screen.height).toBeGreaterThan(4 * (width - screen.width));
  });

  it("draws something sensible whatever size a device claims", () => {
    expect(aspect({ ...phone, screen: [0, 0] })).toBeCloseTo(0.45);
    expect(aspect({ ...phone, screen: [1, 4_000_000_000] })).toBe(0.4);
    expect(aspect({ ...phone, screen: [4_000_000_000, 1] })).toBeCloseTo(1.1);
  });
});
