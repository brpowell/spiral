import { beforeEach, describe, expect, it, onTestFinished, vi } from "vitest";
import { burnError, burnState } from "@/lib/cd/cdBurnTestState";
import type { CdBurnState } from "@/types/cdBurn";
import type { Track } from "@/types/track";

const tauri = vi.hoisted(() => ({
  startCdBurn: vi.fn(),
  cancelCdBurn: vi.fn(async () => {}),
  quitCdBurn: vi.fn(async () => {}),
  dismissCdBurn: vi.fn(async () => {}),
  getCdBurnState: vi.fn(),
  continueCdBurn: vi.fn(async () => {}),
}));
const quitApplication = vi.hoisted(() => vi.fn(async () => {}));

vi.mock("@/lib/tauri", async (original) => ({
  ...(await original<object>()),
  ...tauri,
}));
vi.mock("@/lib/skin/modeWindow/skinModeWindow", () => ({ quitApplication }));
vi.mock("@/lib/scheduling", () => ({
  waitForPaint: async () => {},
  yieldToMain: async () => {},
}));

import { useBackgroundTasksStore } from "./useBackgroundTasksStore";
import { useCdBurnListStore } from "./useCdBurnListStore";
import { useCdBurnStore } from "./useCdBurnStore";
import { useNavigationStore } from "./useNavigationStore";
import { usePlayerStore } from "./usePlayerStore";

// The store schedules toasts through the window, which unit tests don't have.
vi.stubGlobal("window", globalThis);

const store = () => useCdBurnStore.getState();
const toast = () => useBackgroundTasksStore.getState().tasks[0];
const settled = () =>
  vi.waitFor(() => expect(toast().status).not.toBe("running"));

const track = (id: string) =>
  ({
    id,
    title: `Song ${id}`,
    artist: "Artist",
    album: "Album",
    albumArtist: "Band",
    durationSeconds: 60,
    filePath: `/music/${id}.flac`,
  }) as Track;

beforeEach(() => {
  vi.clearAllMocks();
  useCdBurnStore.setState(useCdBurnStore.getInitialState());
  useNavigationStore.getState().setView("library");
  usePlayerStore.setState({ library: [] });
  const list = useCdBurnListStore.getState();
  list.clear();
  list.addGroup({
    kind: "album",
    title: "Album",
    performer: "Band",
    tracks: [track("1"), track("2")],
  });
  list.addTracks([track("3")]);
  // Filling the list shows a toast of its own.
  useBackgroundTasksStore.setState({ tasks: [] });
});

describe("starting", () => {
  it("sends the list with its groups, text and options, and stays on the page", async () => {
    tauri.startCdBurn.mockResolvedValue(burnState());
    useNavigationStore.getState().openCdDrive("disk6");
    // Moved since it was put on the list.
    usePlayerStore.setState({
      library: [{ ...track("2"), filePath: "/moved/2.flac" }],
    });
    store().setOptions({ testFirst: true, verifyAudio: true, speed: 4234 });
    await store().start("disk6", { testBurn: true, speeds: [8467, 4234] });

    expect(tauri.startCdBurn).toHaveBeenCalledWith({
      driveId: "disk6",
      text: {
        title: "Album",
        performer: "Band",
        tracks: ["1", "2", "3"].map((id) => ({
          title: `Song ${id}`,
          performer: "Artist",
        })),
      },
      groups: [
        [
          { path: "/music/1.flac", durationSeconds: 60 },
          { path: "/moved/2.flac", durationSeconds: 60 },
        ],
        [{ path: "/music/3.flac", durationSeconds: 60 }],
      ],
      testFirst: true,
      verifyAudio: true,
      speed: 4234,
      shutdownReason: "Spiral is burning a CD. Stopping now can ruin the disc.",
    });
    expect(useNavigationStore.getState().cdDriveId).toBe("disk6");
    expect(store().burn?.id).toBe("burn-1");
  });

  it("leaves out options this drive doesn't have", async () => {
    tauri.startCdBurn.mockResolvedValue(burnState());
    store().setOptions({ testFirst: true, speed: 4234 });
    await store().start("disk6", { testBurn: false, speeds: [1764] });
    expect(tauri.startCdBurn).toHaveBeenCalledWith(
      expect.objectContaining({ testFirst: false, speed: null }),
    );
  });

  it("says why it can't start and stays on the page", async () => {
    tauri.startCdBurn.mockRejectedValue(
      burnError({ code: "driveInUse", discSpoiled: false }),
    );
    await store().start("disk6", { testBurn: true, speeds: [] });
    expect(toast()).toMatchObject({
      status: "error",
      label: "Couldn't burn the CD",
      detail:
        "The drive is in use. Close other apps that use it, then try again.",
    });
    expect(store().starting).toBe(false);
  });
});

describe("the toast", () => {
  it("follows the same burn the screen shows, and there is only one", async () => {
    store().receive(burnState());
    store().receive(burnState({ progress: 0.75 }));
    expect(useBackgroundTasksStore.getState().tasks).toHaveLength(1);
    await vi.waitFor(() =>
      expect(toast()).toMatchObject({
        label: "Burning CD",
        detail: "Writing tracks, about 2m left",
        stages: [{ done: 1 }, { id: "burn", done: 0.75 }, { done: 0 }],
      }),
    );
    store().receive(
      burnState({ phase: { name: "finishing" }, progress: null }),
    );
    expect(toast().label).toBe("Burning CD");
    expect(toast().detail).toBe("Finalizing the disc…");
    expect(toast().stages).toMatchObject([
      { done: 1 },
      { done: 1 },
      { id: "finish", waiting: true },
    ]);
  });

  it("says why the disc is wanted back, which the CD page doesn't", async () => {
    store().receive(burnState());
    store().receive(burnState({ status: "needsDisc", pass: "test" }));
    await vi.waitFor(() =>
      expect(toast()).toMatchObject({
        label: "Test burn succeeded",
        detail: "Please put the disc back in to continue burning.",
      }),
    );
    store().receive(burnState());
    await vi.waitFor(() =>
      expect(toast()).toMatchObject({
        label: "Burning CD",
        detail: "Writing tracks, about 2m left",
      }),
    );
  });

  it("offers to eject a disc that isn't blank, until it is out", async () => {
    const buttons = () => toast().actions?.map((action) => action.label);
    const needsDisc = (discProblem: CdBurnState["discProblem"]) =>
      store().receive(
        burnState({
          status: "needsDisc",
          pass: "test",
          driveId: "disk7",
          discProblem,
        }),
      );
    needsDisc(burnError({ code: "discNotBlank", discSpoiled: false }));
    await vi.waitFor(() =>
      expect(toast()).toMatchObject({
        label: "Test burn succeeded",
        detail: "The disc you put back in isn't blank, try another.",
      }),
    );
    expect(buttons()).toEqual(["Eject", "View CD"]);
    const invoke = vi.fn(async () => {});
    vi.stubGlobal("__TAURI_INTERNALS__", { invoke });
    toast().actions?.[0].onClick();
    vi.stubGlobal("__TAURI_INTERNALS__", undefined);
    expect(invoke).toHaveBeenCalledWith(
      "eject_cd_disc",
      { driveId: "disk7" },
      undefined,
    );

    needsDisc(null);
    await vi.waitFor(() => expect(buttons()).toEqual(["View CD"]));
    expect(toast().detail).toBe(
      "Please put the disc back in to continue burning.",
    );
    needsDisc(burnError({ code: "noDisc", discSpoiled: false }));
    expect(buttons()).toEqual(["View CD"]);
    expect(toast().detail).toBe(
      "Please put the disc back in to continue burning.",
    );
  });

  it("picks up a burn that was running before the page was loaded", async () => {
    tauri.getCdBurnState.mockResolvedValue(burnState());
    await store().load();
    expect(toast().status).toBe("running");
  });

  it("doesn't bring back a burn that was already over", async () => {
    tauri.getCdBurnState.mockResolvedValue(burnState({ status: "failed" }));
    await store().load();
    expect(useBackgroundTasksStore.getState().tasks).toHaveLength(0);
  });

  it("ends as finished, and goes away on its own", async () => {
    vi.useFakeTimers();
    onTestFinished(() => void vi.useRealTimers());
    store().receive(burnState());
    store().receive(
      burnState({
        status: "finished",
        verification: {
          trackList: "passed",
          cdText: "passed",
          audio: "skipped",
        },
      }),
    );
    await settled();
    expect(toast()).toMatchObject({
      status: "success",
      label: "CD burned successfully!",
      detail: "Album",
    });
    expect(toast().actions ?? []).toHaveLength(0);
    expect(toast().stages).toBeUndefined();
    await vi.advanceTimersByTimeAsync(5000);
    expect(useBackgroundTasksStore.getState().tasks).toHaveLength(0);
  });

  it("stays on the drive's page when the drive gets a new id", () => {
    store().receive(burnState());
    useNavigationStore.getState().openCdDrive("disk6");
    store().receive(burnState({ driveId: "disk7" }));
    expect(useNavigationStore.getState().cdDriveId).toBe("disk7");
  });

  it("ends as a warning, not a failure, when the disc differs", async () => {
    store().receive(burnState());
    store().receive(
      burnState({
        status: "finished",
        verification: {
          trackList: "passed",
          cdText: "failed",
          audio: "skipped",
        },
      }),
    );
    await settled();
    expect(toast()).toMatchObject({
      status: "warning",
      detail: "The track names on the disc don't match the list.",
    });
    toast().actions?.[0].onClick();
    await vi.waitFor(() =>
      expect(useNavigationStore.getState().cdDriveId).toBe("disk6"),
    );
  });

  it("ends as failed, with the reason and the disc's fate", async () => {
    store().receive(burnState());
    store().receive(burnState({ status: "failed", error: burnError() }));
    await settled();
    expect(toast().status).toBe("error");
    expect(toast().label).toBe("Burn failed");
    expect(toast().detail).toBe(
      "Writing failed at 34:12, unfortunately making the disc unusable. It may have been faulty to begin with. Try a new disc, or a lower write speed.",
    );
  });

  it("ends as cancelled", async () => {
    store().receive(burnState());
    store().receive(
      burnState({
        status: "cancelled",
        error: burnError({ code: "cancelled" }),
      }),
    );
    await settled();
    expect(toast()).toMatchObject({
      status: "cancelled",
      label: "Burn cancelled",
      detail: "The disc can no longer be used.",
      actions: undefined,
    });
  });

  it("says nothing about the disc when cancelling left it blank", async () => {
    store().receive(burnState());
    store().receive(
      burnState({
        status: "cancelled",
        error: burnError({ code: "cancelled", discSpoiled: false }),
      }),
    );
    await settled();
    expect(toast().label).toBe("Burn cancelled");
    expect(toast().detail).toBeUndefined();
  });
});

describe("the burn list", () => {
  const verification = (cdText: "passed" | "failed") => ({
    trackList: "passed" as const,
    cdText,
    audio: "skipped" as const,
  });
  const groupCount = () => useCdBurnListStore.getState().groups.length;

  it("is emptied once the disc is burned as planned", () => {
    useCdBurnListStore.getState().setDiscCdText({ discTitle: "My Mix" });
    store().receive(burnState());
    store().receive(
      burnState({ status: "finished", verification: verification("passed") }),
    );
    expect(groupCount()).toBe(0);
    expect(useCdBurnListStore.getState().discTitle).toBeNull();
  });

  it("is kept for the page that's open when the burn finishes", () => {
    useNavigationStore.getState().openCdDrive("disk6");
    store().receive(burnState());
    expect(store().completed).toBeNull();
    store().receive(burnState({ status: "finished" }));
    expect(groupCount()).toBe(0);
    expect(store().completed?.burn.status).toBe("finished");
    expect(store().completed?.groups).toHaveLength(2);
    store().clearCompleted("disk9");
    expect(store().completed).not.toBeNull();
    store().clearCompleted("disk6");
    expect(store().completed).toBeNull();
  });

  it("isn't kept when the user is somewhere else", () => {
    store().receive(burnState());
    store().receive(burnState({ status: "finished" }));
    expect(store().completed).toBeNull();
  });

  it("stays when the disc differs, so it can be burned again", () => {
    store().receive(burnState());
    store().receive(
      burnState({ status: "finished", verification: verification("failed") }),
    );
    expect(groupCount()).toBe(2);
  });

  it.each([
    ["failed", burnState({ status: "failed", error: burnError() })],
    [
      "cancelled",
      burnState({
        status: "cancelled",
        error: burnError({ code: "cancelled" }),
      }),
    ],
  ])("stays when the burn is %s", (_, ended) => {
    store().receive(burnState());
    store().receive(ended);
    expect(groupCount()).toBe(2);
  });

  it("stays when a burn that was already over is read back", async () => {
    tauri.getCdBurnState.mockResolvedValue(
      burnState({ status: "finished", verification: verification("passed") }),
    );
    await store().load();
    expect(groupCount()).toBe(2);
  });
});

describe("cancelling", () => {
  it("asks first when it would ruin the disc", async () => {
    store().receive(burnState());
    store().requestCancel();
    expect(store().cancelPromptOpen).toBe(true);
    expect(tauri.cancelCdBurn).not.toHaveBeenCalled();
    await store().resolveCancelPrompt(false);
    expect(tauri.cancelCdBurn).not.toHaveBeenCalled();
    store().requestCancel();
    await store().resolveCancelPrompt(true);
    expect(tauri.cancelCdBurn).toHaveBeenCalledOnce();
  });

  it("just stops a test burn", () => {
    store().receive(burnState({ pass: "test", cancelSpoilsDisc: false }));
    store().requestCancel();
    expect(store().cancelPromptOpen).toBe(false);
    expect(tauri.cancelCdBurn).toHaveBeenCalledOnce();
  });

  it("does nothing when it is too late, and takes the question back", () => {
    store().receive(burnState());
    store().requestCancel();
    store().receive(burnState({ canCancel: false }));
    expect(store().cancelPromptOpen).toBe(false);
    store().requestCancel();
    expect(tauri.cancelCdBurn).not.toHaveBeenCalled();
  });
});

describe("quitting", () => {
  it("quits only once the drive has stopped", async () => {
    store().receive(burnState());
    store().openQuitPrompt();
    expect(store().quitPromptOpen).toBe(true);
    await store().resolveQuitPrompt(true);
    expect(tauri.quitCdBurn).toHaveBeenCalledOnce();
    expect(quitApplication).not.toHaveBeenCalled();
    store().receive(burnState({ status: "cancelled" }));
    expect(quitApplication).toHaveBeenCalledOnce();
  });

  it("skips the checks when the disc is already being closed", async () => {
    store().receive(
      burnState({ canCancel: false, phase: { name: "finishing" } }),
    );
    store().openQuitPrompt();
    const quit = store().resolveQuitPrompt(true);
    // The checks begin just as the user confirms.
    store().receive(burnState({ phase: { name: "verifying" } }));
    await quit;
    expect(tauri.quitCdBurn).toHaveBeenCalledOnce();
    expect(tauri.cancelCdBurn).not.toHaveBeenCalled();
    store().receive(burnState({ status: "finished" }));
    expect(quitApplication).toHaveBeenCalledOnce();
  });

  it.each([
    ["the burn failed", burnState({ status: "failed", canCancel: false })],
    [
      "the disc isn't right",
      burnState({
        status: "finished",
        verification: {
          trackList: "passed",
          cdText: "skipped",
          audio: "failed",
        },
      }),
    ],
  ])("stays open to say so when %s", async (_, ended) => {
    store().receive(
      burnState({ canCancel: false, phase: { name: "finishing" } }),
    );
    store().openQuitPrompt();
    await store().resolveQuitPrompt(true);
    store().receive(ended);
    expect(quitApplication).not.toHaveBeenCalled();
    expect(store().quitting).toBe(false);
    expect(store().quitPromptOpen).toBe(false);
  });

  it("keeps burning if the user thinks better of it", async () => {
    store().receive(burnState());
    store().openQuitPrompt();
    await store().resolveQuitPrompt(false);
    store().receive(burnState({ status: "finished" }));
    expect(tauri.quitCdBurn).not.toHaveBeenCalled();
    expect(quitApplication).not.toHaveBeenCalled();
  });
});
