import { create } from "zustand";
import { insertFakeCd, setFakeCdDrive } from "@/lib/tauri";
import { useBackgroundTasksStore } from "@/store/useBackgroundTasksStore";

/**
 * DEV-only: the simulated CD burner behind Developer → CD Burner. Debug builds
 * have it; see `cd/burn/job/simulated.rs`. The menu is English only, like the
 * rest of the Developer menu.
 */

/** What can go wrong, as the backend names it, and how the menu says it. */
export const DEV_CD_BURNER_QUIRKS = [
  { id: "slow", label: "Slow (8x)" },
  { id: "ejectsAfterTest", label: "Pushes the Disc Out After a Test" },
  { id: "noTestBurn", label: "No Test Burns" },
  { id: "noCdText", label: "No CD-Text" },
  { id: "trackAtOnceOnly", label: "No Gapless or CD-Text" },
  { id: "cantBurn", label: "Can't Burn" },
  { id: "shortDisc", label: "Short Disc (21 min)" },
  { id: "refusesCueSheet", label: "Refuses the First Cue Sheet" },
  { id: "stalls", label: "Computer Stalls 4 s at 0:40" },
  { id: "writeFails", label: "Write Fails at 0:40" },
  { id: "dropsOut", label: "Unplugged at 0:40" },
  { id: "damagesTitles", label: "Names Read Back Wrong" },
  { id: "damagesAudio", label: "Audio Reads Back Wrong" },
  { id: "unreadable", label: "Disc Can't Be Read Back" },
] as const;

export type DevCdBurnerQuirk = (typeof DEV_CD_BURNER_QUIRKS)[number]["id"];

interface DevCdBurnerSettings {
  /** Applied with the next blank disc. */
  quirks: DevCdBurnerQuirk[];
  /** Burns and checks run ten times faster than the drive would. */
  fast: boolean;
}

const STORAGE_KEY = "spiral:dev:cdBurner";

function loadSettings(): DevCdBurnerSettings {
  try {
    const saved = JSON.parse(localStorage.getItem(STORAGE_KEY) ?? "null");
    const known = new Set<string>(DEV_CD_BURNER_QUIRKS.map((q) => q.id));
    return {
      quirks: Array.isArray(saved?.quirks)
        ? saved.quirks.filter((id: unknown) => known.has(String(id)))
        : [],
      fast: saved?.fast === true,
    };
  } catch {
    return { quirks: [], fast: false };
  }
}

export const useDevCdBurnerStore = create<DevCdBurnerSettings>(loadSettings);

function change(
  update: (settings: DevCdBurnerSettings) => Partial<DevCdBurnerSettings>,
) {
  useDevCdBurnerStore.setState(update);
  localStorage.setItem(
    STORAGE_KEY,
    JSON.stringify(useDevCdBurnerStore.getState()),
  );
}

async function tell(action: Promise<unknown>): Promise<void> {
  try {
    await action;
  } catch (error) {
    useBackgroundTasksStore.getState().showErrorToast({
      label: "Simulated CD burner",
      detail: String(error),
    });
  }
}

/** The menu's actions. */
export const devCdBurner = {
  quirks: DEV_CD_BURNER_QUIRKS,
  hasQuirk: (id: DevCdBurnerQuirk) =>
    useDevCdBurnerStore.getState().quirks.includes(id),
  toggleQuirk: (id: DevCdBurnerQuirk) =>
    change(({ quirks }) => ({
      quirks: quirks.includes(id)
        ? quirks.filter((quirk) => quirk !== id)
        : [...quirks, id],
    })),
  isFast: () => useDevCdBurnerStore.getState().fast,
  toggleFast: () => change(({ fast }) => ({ fast: !fast })),
  /** Plugs the burner in if needed, with a new blank disc and the chosen quirks. */
  insertBlankCd: () => {
    const { quirks, fast } = useDevCdBurnerStore.getState();
    return tell(setFakeCdDrive([...quirks, ...(fast ? ["fast"] : [])]));
  },
  /** Puts back the disc the burner pushed out after a test burn. */
  putDiscBack: () => tell(insertFakeCd()),
  unplug: () => tell(setFakeCdDrive(null)),
};

export type DevCdBurnerMenu = typeof devCdBurner;
