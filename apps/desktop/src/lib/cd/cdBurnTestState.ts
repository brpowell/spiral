import type { CdBurnError, CdBurnState } from "@/types/cdBurn";

/** For tests and the Toast Lab: a burn halfway through track 2, with anything changed. */
export function burnState(change: Partial<CdBurnState> = {}): CdBurnState {
  return {
    id: "burn-1",
    driveId: "disk6",
    driveName: "Test Burner",
    discTitle: "Album",
    trackCount: 3,
    testFirst: false,
    verifyAudio: false,
    status: "running",
    pass: "burn",
    phase: { name: "track", number: 2, of: 3 },
    progress: 0.5,
    secondsLeft: 95,
    buffer: { drivePercent: 96, ourPercent: 100 },
    underrunPauses: 0,
    speed: { requested: null, actual: 4234 },
    downgrades: [],
    textChanges: [],
    cancelling: false,
    canCancel: true,
    cancelSpoilsDisc: true,
    discProblem: null,
    error: null,
    verification: null,
    ...change,
  };
}

/** For tests and the Toast Lab: a write error in the middle of a real burn. */
export function burnError(change: Partial<CdBurnError> = {}): CdBurnError {
  return {
    code: "writeFailed",
    message: "Burn failed at 34:12.",
    phase: { name: "track", number: 2, of: 3 },
    sector: (34 * 60 + 12) * 75,
    track: null,
    retry: "newDiscOrLowerSpeed",
    discSpoiled: true,
    ...change,
  };
}
