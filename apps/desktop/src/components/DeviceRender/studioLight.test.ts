import { DataUtils } from "three";
import { expect, it } from "vitest";
import { studioLight } from "./studioLight";

it("lights both side edges well above the face between them", () => {
  const { data, width, height } = studioLight().image;
  const red = Array.from(data as Uint16Array)
    .filter((_, i) => i % 4 === 0)
    .map((half) => DataUtils.fromHalfFloat(half));
  expect(red).toHaveLength(width * height);
  expect(red.every((light) => light > 0 && Number.isFinite(light))).toBe(true);

  const middle = (height / 2) * width;
  const face = red[middle + width / 2];
  expect(red[middle]).toBeGreaterThan(face * 3);
  expect(red[middle + width - 1]).toBeGreaterThan(face * 3);
});
