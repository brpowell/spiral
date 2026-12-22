import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  checkForAvailableUpdate,
  createMockAvailableUpdate,
  downloadAndInstallPendingUpdate,
  isUpdaterEnabled,
  MOCK_UPDATE_VERSION,
  UPDATER_ENABLE_ENV,
} from "./updater";

const plugin = vi.hoisted(() => ({
  check: vi.fn(),
  relaunch: vi.fn(async () => {}),
}));
vi.mock("@tauri-apps/plugin-updater", () => ({ check: plugin.check }));
vi.mock("@tauri-apps/plugin-process", () => ({ relaunch: plugin.relaunch }));
vi.mock("./windows/windowRole", () => ({ isTauri: () => true }));

describe("downloadAndInstallPendingUpdate", () => {
  const downloadAndInstall = vi.fn(async () => {});

  beforeEach(async () => {
    vi.clearAllMocks();
    vi.stubEnv("SPIRAL_ENABLE_UPDATER", "1");
    plugin.check.mockResolvedValue({
      version: "0.2.0",
      currentVersion: "0.1.0",
      downloadAndInstall,
      close: async () => {},
    });
    await checkForAvailableUpdate();
  });

  afterEach(() => vi.unstubAllEnvs());

  it("can be tried again when a check finished meanwhile", async () => {
    downloadAndInstall.mockImplementationOnce(async () => {
      plugin.check.mockResolvedValueOnce(null);
      await checkForAvailableUpdate();
      throw new Error("signature failed");
    });
    const install = () => downloadAndInstallPendingUpdate(vi.fn(), () => true);
    await expect(install()).rejects.toThrow("signature failed");
    await expect(install()).resolves.toBe(true);
  });

  it("restarts into the update", async () => {
    await expect(
      downloadAndInstallPendingUpdate(vi.fn(), () => true),
    ).resolves.toBe(true);
    expect(plugin.relaunch).toHaveBeenCalledOnce();
  });

  it("asks once it is installed, and doesn't restart on a no", async () => {
    const mayRestart = vi.fn(() => {
      expect(downloadAndInstall).toHaveBeenCalledOnce();
      return false;
    });
    await expect(
      downloadAndInstallPendingUpdate(vi.fn(), mayRestart),
    ).resolves.toBe(false);
    expect(mayRestart).toHaveBeenCalledOnce();
    expect(plugin.relaunch).not.toHaveBeenCalled();
  });
});

describe("isUpdaterEnabled", () => {
  it("is always on outside DEV", () => {
    expect(isUpdaterEnabled({ isDev: false })).toBe(true);
    expect(isUpdaterEnabled({ isDev: false, enableFlag: undefined })).toBe(
      true,
    );
  });

  it("is off in DEV without an override", () => {
    expect(isUpdaterEnabled({ isDev: true, enableFlag: undefined })).toBe(
      false,
    );
    expect(isUpdaterEnabled({ isDev: true, enableFlag: "" })).toBe(false);
    expect(isUpdaterEnabled({ isDev: true, enableFlag: "0" })).toBe(false);
  });

  it(`turns on in DEV when ${UPDATER_ENABLE_ENV} is 1 or true`, () => {
    expect(isUpdaterEnabled({ isDev: true, enableFlag: "1" })).toBe(true);
    expect(isUpdaterEnabled({ isDev: true, enableFlag: "true" })).toBe(true);
    expect(isUpdaterEnabled({ isDev: true, enableFlag: "TRUE" })).toBe(true);
    expect(isUpdaterEnabled({ isDev: true, enableFlag: " 1 " })).toBe(true);
  });
});

describe("createMockAvailableUpdate", () => {
  it("builds a fake pending update with the mock version", () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date("2026-08-26T15:00:00.000Z"));

    const update = createMockAvailableUpdate("1.2.3");

    expect(update).toEqual({
      version: MOCK_UPDATE_VERSION,
      currentVersion: "1.2.3",
      date: "2026-08-26T15:00:00.000Z",
      body: expect.stringContaining("### Features"),
    });
    expect(update.body).toContain("Simulated release");

    vi.useRealTimers();
  });
});
