import { expect, it } from "vitest";
import { flick } from "./flick";

const FULL_TURN = Math.PI * 2;
const FRAME = 1 / 60;

it("gets going at once, then only slows, and ends as it began", () => {
  const angles = [0];
  for (let i = 1; !flick(i * FRAME).done; i++) {
    angles.push(flick(i * FRAME).angle);
  }
  const speeds = angles.slice(1).map((angle, i) => (angle - angles[i]) / FRAME);
  const fastest = speeds.indexOf(Math.max(...speeds));
  expect(fastest * FRAME).toBeLessThan(0.2);
  for (let i = fastest + 1; i < speeds.length; i++) {
    expect(speeds[i]).toBeLessThan(speeds[i - 1]);
  }
  // Under a quarter turn a frame, or the eye loses which way it goes.
  expect(speeds[fastest] * FRAME).toBeLessThan(FULL_TURN / 4);
  expect(speeds[speeds.length - 1]).toBeLessThan(0.1);
  const last = angles[angles.length - 1];
  expect(last).toBeGreaterThan(FULL_TURN);
  expect(Math.cos(last)).toBeGreaterThan(0.9999);
  expect(flick(60)).toEqual({ angle: 0, done: true });
});
