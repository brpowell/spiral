import { DataUtils } from "three";
import { expect, it } from "vitest";
import { studioLight } from "./studioLight";

function reds(roughness?: number) {
  const { data, width, height } = studioLight(roughness).image;
  const red = Array.from(data as Uint16Array)
    .filter((_, i) => i % 4 === 0)
    .map((half) => DataUtils.fromHalfFloat(half));
  return { red, width, height };
}

it("lights both side edges well above the face between them", () => {
  const { red, width, height } = reds();
  expect(red).toHaveLength(width * height);
  expect(red.every((light) => light > 0 && Number.isFinite(light))).toBe(true);

  const middle = (height / 2) * width;
  const face = red[middle + width / 2];
  expect(red[middle]).toBeGreaterThan(face * 3);
  expect(red[middle + width - 1]).toBeGreaterThan(face * 3);
});

it("reflects the panels more softly when rougher", () => {
  const contrast = (red: number[]) => Math.max(...red) / Math.min(...red);
  expect(contrast(reds(0.9).red)).toBeLessThan(contrast(reds().red) / 2);
});
