import { describe, expect, it } from "vitest";
import { trackBurnStages } from "@/lib/cd/burnStages";
import { burnState } from "@/lib/cd/cdBurnTestState";
import type { CdBurnState } from "@/types/cdBurn";

type Change = Partial<CdBurnState>;

const phase = (name: CdBurnState["phase"]["name"], change: Change = {}) => ({
  phase: { name },
  progress: null,
  ...change,
});

/** What the bar shows after each state: "~" for a stage that pulses. */
function follow(options: Change, changes: Change[]): string[] {
  const stages = trackBurnStages();
  return changes.map((change) =>
    stages(burnState({ ...options, ...change }))
      .map(({ done, waiting }) => (waiting ? "~" : String(done)))
      .join(" "),
  );
}

describe("the stages of a burn", () => {
  it("only has the ones the burn was started with", () => {
    const ids = (change: Change) =>
      trackBurnStages()(burnState(change)).map(({ id }) => id);
    expect(ids({})).toEqual(["prepare", "burn", "finish"]);
    expect(ids({ testFirst: true, verifyAudio: true })).toEqual([
      "prepare",
      "test",
      "burn",
      "finish",
      "verify",
    ]);
  });

  it("fills them in turn", () => {
    expect(
      follow({}, [
        phase("checking"),
        phase("preparingAudio", { progress: 0.5 }),
        // The drive is checked again: that isn't back to the start.
        phase("checking"),
        phase("calibrating"),
        phase("leadIn", { progress: 0 }),
        phase("track", { progress: 0.4 }),
        phase("leadOut", { progress: 1 }),
        phase("finishing"),
        phase("verifying"),
      ]),
    ).toEqual([
      "~ 0 0",
      "0.5 0 0",
      "1 ~ 0",
      "1 ~ 0",
      "1 ~ 0",
      "1 0.4 0",
      "1 1 ~",
      "1 1 ~",
      "1 1 ~",
    ]);
  });

  it("holds its place while the disc is out after a test burn", () => {
    const test = { pass: "test" } as const;
    expect(
      follow({ testFirst: true, verifyAudio: true }, [
        phase("checking", test),
        phase("preparingAudio", { ...test, progress: 0.9 }),
        phase("checking", test),
        phase("track", { ...test, progress: 0.5 }),
        phase("finishing", test),
        phase("finishing", { ...test, status: "needsDisc" }),
        phase("checking", test),
        phase("checking"),
        phase("track", { progress: 0.5 }),
        phase("finishing"),
        phase("verifying"),
        phase("verifying", { progress: 0.5 }),
      ]),
    ).toEqual([
      "~ 0 0 0 0",
      "0.9 0 0 0 0",
      "1 ~ 0 0 0",
      "1 0.5 0 0 0",
      "1 1 0 0 0",
      "1 1 0 0 0",
      "1 1 ~ 0 0",
      "1 1 ~ 0 0",
      "1 1 0.5 0 0",
      "1 1 1 ~ 0",
      "1 1 1 1 ~",
      "1 1 1 1 0.5",
    ]);
  });

  it("stops where it was when the burn is cancelled", () => {
    expect(
      follow({}, [
        phase("track", { progress: 0.4 }),
        phase("track", { cancelling: true }),
      ]),
    ).toEqual(["1 0.4 0", "1 0.4 0"]);
    expect(follow({}, [phase("leadIn", { cancelling: true })])).toEqual([
      "1 0 0",
    ]);
  });
});
