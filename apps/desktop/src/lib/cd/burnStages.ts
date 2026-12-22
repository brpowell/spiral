import { burnStep } from "@/lib/cd/cdBurnText";
import type { ProgressStage } from "@/components/common/StagedProgressBar/StagedProgressBar";
import type { CdBurnState } from "@/types/cdBurn";

type StageId = "prepare" | "test" | "burn" | "finish" | "verify";

/** About how long each takes next to the others. Only decides how wide it's drawn. */
const WEIGHTS: Record<StageId, number> = {
  prepare: 1.5,
  test: 5,
  burn: 5,
  finish: 1.5,
  verify: 3,
};

function stageIds({ testFirst, verifyAudio }: CdBurnState): StageId[] {
  return [
    "prepare",
    ...(testFirst ? (["test"] as const) : []),
    "burn",
    "finish",
    ...(verifyAudio ? (["verify"] as const) : []),
  ];
}

/**
 * Follows one burn through the stages it was started with. It has to see every
 * state in turn: the drive is checked again before each pass, and that check
 * looks just like the one the burn starts with.
 */
export function trackBurnStages(): (burn: CdBurnState) => ProgressStage[] {
  let prepared = false;
  let tested = false;
  let last: ProgressStage[] | null = null;

  /** The stage a running burn is in, and how much of it is known to be done. */
  const current = (burn: CdBurnState): [StageId, number | null] => {
    const testing = burn.pass === "test";
    const step = burnStep(burn);
    if (step !== "checking") prepared = true;
    switch (step) {
      case "checking":
        if (!prepared) return ["prepare", null];
        return [testing && !tested ? "test" : "burn", null];
      case "preparingAudio":
        return ["prepare", burn.progress];
      case "starting":
        return [testing ? "test" : "burn", null];
      case "tracks":
        return [testing ? "test" : "burn", burn.progress];
      case "finalizing":
        // What's left of a test is too short for a stage of its own.
        return testing ? ["test", 1] : ["finish", null];
      case "verifying":
      case "comparing":
        return [burn.verifyAudio ? "verify" : "finish", burn.progress];
    }
  };

  return (burn) => {
    if (burn.cancelling && last) {
      return last.map((stage) => ({ ...stage, waiting: false }));
    }
    const ids = stageIds(burn);
    let at: number;
    let done: number | null;
    if (burn.status === "needsDisc") {
      prepared = tested = true;
      [at, done] = [ids.indexOf("burn"), 0];
    } else {
      const [id, progress] = current(burn);
      [at, done] = [ids.indexOf(id), progress];
    }
    last = ids.map((id, index) => ({
      id,
      weight: WEIGHTS[id],
      done: index < at ? 1 : index > at ? 0 : (done ?? 0),
      waiting: index === at && done == null && !burn.cancelling,
    }));
    return last;
  };
}
