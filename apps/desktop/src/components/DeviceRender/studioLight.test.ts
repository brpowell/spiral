import { DataUtils } from "three";
import { expect, it } from "vitest";
import { studioLight } from "./studioLight";

function reds(finish?: "metal" | "matte") {
  const { data, width, height } = studioLight(finish).image;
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

it("lights matte gently, with no highlights", () => {
  const { red, width, height } = reds("matte");
  // Facing the camera and up to a few degrees off it, as the back is.
  const middle = (height / 2) * width + width / 2;
  const near = [-2, -1, 0, 1, 2].flatMap((dy) =>
    [-2, -1, 0, 1, 2].map((dx) => red[middle + dy * width + dx]),
  );
  expect(Math.max(...near) / Math.min(...near)).toBeLessThan(1.3);
});
