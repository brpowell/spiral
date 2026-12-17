import { describe, expect, it } from "vitest";
import {
  HEALTHY_AFTER_MS,
  LIFETIME_RESTART_LIMIT,
  MAX_RESTART_BACKOFF_MS,
  RESTART_BACKOFF_MS,
  RESTART_LIMIT,
  VizRestartPolicy,
} from "./restartPolicy";

/** Restarts until the policy gives up, or `max` tries. Returns how many. */
function restartsUntilGiveUp(
  policy: VizRestartPolicy,
  cycle: (now: number) => number,
  max = 1000,
): number {
  let now = 0;
  for (let i = 0; i < max; i++) {
    now = cycle(now);
    if (policy.failed(now).action === "give-up") return i;
  }
  return max;
}

describe("VizRestartPolicy", () => {
  it("restarts a few times, then gives up for good", () => {
    const policy = new VizRestartPolicy();
    for (let i = 0; i < RESTART_LIMIT; i++) {
      expect(policy.failed(i * 1000).action).toBe("restart");
    }
    expect(policy.failed(RESTART_LIMIT * 1000).action).toBe("give-up");
    expect(policy.givenUp).toBe(true);
    expect(policy.failed(10_000_000).action).toBe("give-up");
  });

  it("doesn't forget failures just because time passed", () => {
    // A pack that stalls ~10 s each time (WebGL init budget, then the first
    // frame's) used to slip under a 30 s window forever.
    const policy = new VizRestartPolicy();
    const restarts = restartsUntilGiveUp(policy, (now) => now + 10_000);
    expect(restarts).toBe(RESTART_LIMIT);
  });

  it("doesn't let a pack that draws once and dies restart forever", () => {
    const policy = new VizRestartPolicy();
    const restarts = restartsUntilGiveUp(policy, (now) => {
      policy.started(now);
      policy.drew(now + 100);
      return now + 1000;
    });
    expect(restarts).toBe(RESTART_LIMIT);
  });

  it("caps restarts for a pack that draws a while, then throws", () => {
    const policy = new VizRestartPolicy();
    const restarts = restartsUntilGiveUp(policy, (now) => {
      policy.started(now);
      policy.drew(now + HEALTHY_AFTER_MS + 1);
      return now + HEALTHY_AFTER_MS + 2;
    });
    expect(restarts).toBe(LIFETIME_RESTART_LIMIT);
  });

  it("forgets failures in a row once the sandbox has drawn for a while", () => {
    const policy = new VizRestartPolicy();
    for (let i = 0; i < RESTART_LIMIT; i++) policy.failed(i);
    policy.started(10);
    policy.drew(10 + HEALTHY_AFTER_MS);
    expect(policy.failed(20 + HEALTHY_AFTER_MS).action).toBe("restart");
  });

  it("waits longer before each restart", () => {
    const policy = new VizRestartPolicy(Infinity, Infinity);
    const delays = Array.from({ length: 10 }, (_, i) => {
      const decision = policy.failed(i);
      return decision.action === "restart" ? decision.delayMs : -1;
    });
    expect(delays.slice(0, 3)).toEqual([
      RESTART_BACKOFF_MS,
      RESTART_BACKOFF_MS * 2,
      RESTART_BACKOFF_MS * 4,
    ]);
    expect(Math.max(...delays)).toBe(MAX_RESTART_BACKOFF_MS);
  });
});
