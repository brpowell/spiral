import { describe, expect, it } from "vitest";
import { spinDown } from "./spinDown";

const FULL = 63;
const FRAME = 1 / 60;

/** Every frame of a stop, the last one at rest. */
function frames(angle: number, speed: number) {
  const at = spinDown(angle, speed, FULL);
  const all = [at(0)];
  while (!all[all.length - 1].done) all.push(at(all.length * FRAME));
  return all;
}

describe("spinDown", () => {
  it.each([
    [0.3, FULL],
    [3, FULL],
    [6.2, FULL],
    [1, 20],
    [5, 4],
  ])("glides from %f to upright without a jump, at %f", (angle, speed) => {
    const all = frames(angle, speed);
    expect(all[0].angle).toBeCloseTo(angle);
    expect(all[0].speed).toBeCloseTo(speed);
    // It's all but there, and all but still, before it stops.
    const last = all[all.length - 2];
    expect(Math.cos(last.angle)).toBeGreaterThan(0.9999);
    expect(last.speed).toBeLessThan(0.05);
    expect(all[all.length - 1]).toMatchObject({ angle: 0, speed: 0 });
    for (let i = 1; i < all.length; i++) {
      expect(all[i].speed).toBeLessThanOrEqual(all[i - 1].speed);
    }
  });

  it("eases into it, and takes about as long wherever it is", () => {
    const [first, second] = frames(1, FULL);
    expect(first.speed - second.speed).toBeLessThan(0.02);
    for (const angle of [0.1, 2, 4, 6]) {
      const seconds = frames(angle, FULL).length * FRAME;
      expect(seconds).toBeGreaterThan(4.9);
      expect(seconds).toBeLessThan(5.4);
    }
  });
});
