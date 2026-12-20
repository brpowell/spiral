import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { PairedDevice } from "@/types/libraryHost";

const { mockListen, mockListPairedDevices, handlers } = vi.hoisted(() => ({
  mockListen: vi.fn(),
  mockListPairedDevices: vi.fn(),
  handlers: new Map<string, () => void>(),
}));

vi.mock("@tauri-apps/api/event", () => ({ listen: mockListen }));

vi.mock("@/lib/tauri", () => ({
  LIBRARY_HOST_DEVICES_EVENT: "library-host://devices",
  listPairedDevices: mockListPairedDevices,
}));

import {
  refreshPairedDevices,
  resetPairedDevicesForTests,
  startPairedDevices,
  usePairedDevicesStore,
} from "./usePairedDevicesStore";

function device(id: string, name: string): PairedDevice {
  return {
    id,
    name,
    pairedAtMs: 1,
    lastSeenAtMs: 1,
    lastSyncedAtMs: null,
    lastSyncedRev: null,
    supportsDownloads: false,
    freeBytes: null,
    totalBytes: null,
    shape: null,
  };
}

function names() {
  return usePairedDevicesStore.getState().devices.map((d) => d.name);
}

describe("usePairedDevicesStore", () => {
  beforeEach(() => {
    handlers.clear();
    mockListen.mockImplementation(async (name: string, handler: () => void) => {
      handlers.set(name, handler);
      return vi.fn();
    });
    mockListPairedDevices.mockResolvedValue([
      device("b", "Phone"),
      device("a", "iPad"),
    ]);
  });

  afterEach(() => {
    resetPairedDevicesForTests();
    vi.clearAllMocks();
  });

  it("loads once, sorted, and subscribes once", async () => {
    await Promise.all([startPairedDevices(), startPairedDevices()]);
    expect(mockListen).toHaveBeenCalledTimes(1);
    expect(mockListPairedDevices).toHaveBeenCalledTimes(1);
    expect(usePairedDevicesStore.getState().loaded).toBe(true);
    expect(names()).toEqual(["iPad", "Phone"]);
  });

  it("reloads when the device list changes", async () => {
    await startPairedDevices();
    mockListPairedDevices.mockResolvedValue([device("c", "Laptop")]);
    handlers.get("library-host://devices")?.();
    await vi.waitFor(() => expect(names()).toEqual(["Laptop"]));
  });

  it("keeps the newest answer when reloads overlap", async () => {
    let resolveSlow: (devices: PairedDevice[]) => void = () => {};
    mockListPairedDevices
      .mockReturnValueOnce(
        new Promise<PairedDevice[]>((resolve) => (resolveSlow = resolve)),
      )
      .mockResolvedValueOnce([device("new", "New")]);
    const slow = refreshPairedDevices();
    await refreshPairedDevices();
    resolveSlow([device("old", "Old")]);
    await slow;
    expect(names()).toEqual(["New"]);
  });

  it("keeps the last list when a reload fails", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    await startPairedDevices();
    mockListPairedDevices.mockRejectedValue(new Error("nope"));
    await refreshPairedDevices();
    expect(names()).toEqual(["iPad", "Phone"]);
  });
});
