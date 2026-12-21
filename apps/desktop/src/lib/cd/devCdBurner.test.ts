// @vitest-environment happy-dom
import { beforeEach, describe, expect, it, vi } from "vitest";

const tauri = vi.hoisted(() => ({
  setFakeCdDrive: vi.fn(async () => {}),
  insertFakeCd: vi.fn(async () => {}),
}));
vi.mock("@/lib/tauri", () => tauri);

import { useBackgroundTasksStore } from "@/store/useBackgroundTasksStore";
import { devCdBurner, useDevCdBurnerStore } from "./devCdBurner";

beforeEach(() => {
  vi.clearAllMocks();
  localStorage.clear();
  useDevCdBurnerStore.setState({ quirks: [], fast: false });
  useBackgroundTasksStore.setState({ tasks: [] });
});

describe("the simulated CD burner", () => {
  it("gets a blank disc with the chosen quirks, fast if asked", async () => {
    devCdBurner.toggleQuirk("writeFails");
    devCdBurner.toggleQuirk("slow");
    devCdBurner.toggleQuirk("slow");
    devCdBurner.toggleFast();
    await devCdBurner.insertBlankCd();
    expect(tauri.setFakeCdDrive).toHaveBeenCalledWith(["writeFails", "fast"]);
  });

  it("remembers its settings for the next launch", () => {
    devCdBurner.toggleQuirk("ejectsAfterTest");
    expect(JSON.parse(localStorage.getItem("spiral:dev:cdBurner")!)).toEqual({
      quirks: ["ejectsAfterTest"],
      fast: false,
    });
  });

  it("puts the disc back and unplugs", async () => {
    await devCdBurner.putDiscBack();
    await devCdBurner.unplug();
    expect(tauri.insertFakeCd).toHaveBeenCalledOnce();
    expect(tauri.setFakeCdDrive).toHaveBeenCalledWith(null);
  });

  it("says why it can't, such as while burning", async () => {
    tauri.setFakeCdDrive.mockRejectedValueOnce(
      "Wait for the burn to end first.",
    );
    await devCdBurner.insertBlankCd();
    expect(useBackgroundTasksStore.getState().tasks[0]).toMatchObject({
      status: "error",
      detail: "Wait for the burn to end first.",
    });
  });
});
