import { describe, expect, it } from "vitest";
import {
  HEALTHY_AFTER_MS,
  RESTART_LIMIT,
  RESTART_WINDOW_MS,
  VizRestartPolicy,
} from "./restartPolicy";

describe("VizRestartPolicy", () => {
  it("restarts a few times, then gives up for good", () => {
    const policy = new VizRestartPolicy();
    for (let i = 0; i < RESTART_LIMIT; i++) {
      expect(policy.failed(i * 1000)).toBe("restart");
    }
    expect(policy.failed(RESTART_LIMIT * 1000)).toBe("give-up");
    expect(policy.givenUp).toBe(true);
    expect(policy.failed(RESTART_LIMIT * 1000 + RESTART_WINDOW_MS * 10)).toBe(
      "give-up",
    );
  });

  it("forgets failures older than the window", () => {
    const policy = new VizRestartPolicy();
    for (let i = 0; i < RESTART_LIMIT; i++) policy.failed(i);
    expect(policy.failed(RESTART_WINDOW_MS + RESTART_LIMIT)).toBe("restart");
  });

  it("counts failures before the first frame", () => {
    const policy = new VizRestartPolicy();
    const decisions = Array.from({ length: RESTART_LIMIT + 1 }, (_, i) =>
      policy.failed(i),
    );
    expect(decisions.at(-1)).toBe("give-up");
  });

  it("does not let a pack that draws once and dies restart forever", () => {
    const policy = new VizRestartPolicy();
    let now = 0;
    let last = "restart";
    for (let i = 0; i <= RESTART_LIMIT && last === "restart"; i++) {
      policy.started(now);
      policy.drew(now + 100);
      now += 1000;
      last = policy.failed(now);
    }
    expect(last).toBe("give-up");
  });

  it("forgets failures once the sandbox has drawn for a while", () => {
    const policy = new VizRestartPolicy();
    for (let i = 0; i < RESTART_LIMIT; i++) policy.failed(i);
    policy.started(10);
    policy.drew(10 + HEALTHY_AFTER_MS);
    expect(policy.failed(20 + HEALTHY_AFTER_MS)).toBe("restart");
  });
});
