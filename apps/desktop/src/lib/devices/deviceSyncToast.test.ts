// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useBackgroundTasksStore } from "@/store/useBackgroundTasksStore";
import { useConnectedDevicesStore } from "@/store/useConnectedDevicesStore";
import { usePairedDevicesStore } from "@/store/usePairedDevicesStore";
import type { PairedDevice } from "@/types/libraryHost";
import {
  DEVICE_SYNC_TOAST_DELAY_MS,
  startDeviceSyncToasts,
} from "./deviceSyncToast";

vi.mock("@/lib/scheduling", () => ({
  waitForPaint: () => Promise.resolve(),
  yieldToMain: () => Promise.resolve(),
}));
vi.mock("@/store/useConnectedDevicesStore", async () => {
  const { create } = await import("zustand");
  return {
    useConnectedDevicesStore: create(() => ({ syncing: {} })),
    startConnectedDevices: () => Promise.resolve(),
  };
});
vi.mock("@/store/usePairedDevicesStore", async () => {
  const { create } = await import("zustand");
  return {
    usePairedDevicesStore: create(() => ({ devices: [] })),
    startPairedDevices: () => Promise.resolve(),
  };
});

const tasks = () => useBackgroundTasksStore.getState().tasks;
const sync = async (syncing: Record<string, number>) => {
  useConnectedDevicesStore.setState({ syncing });
  await vi.advanceTimersByTimeAsync(0);
};
const wait = (ms: number) => vi.advanceTimersByTimeAsync(ms);

describe("startDeviceSyncToasts", () => {
  let stop: () => void;

  beforeEach(() => {
    vi.useFakeTimers();
    useBackgroundTasksStore.setState({ tasks: [] });
    useConnectedDevicesStore.setState({ syncing: {} });
    usePairedDevicesStore.setState({
      devices: [
        { id: "phone", name: "Phone" },
        { id: "tablet", name: "Tablet" },
      ] as PairedDevice[],
    });
    stop = startDeviceSyncToasts();
  });

  afterEach(() => {
    stop();
    vi.useRealTimers();
  });

  it("shows a long sync's progress until it ends", async () => {
    await sync({ phone: 10 });
    await wait(DEVICE_SYNC_TOAST_DELAY_MS - 1);
    expect(tasks()).toEqual([]);

    await wait(1);
    expect(tasks()).toMatchObject([
      {
        label: "Syncing…",
        detail: "Phone",
        status: "running",
        progress: { current: 10, total: 100 },
        progressDisplay: "bar",
      },
    ]);

    await sync({ phone: 42 });
    expect(tasks()).toMatchObject([{ progress: { current: 42 } }]);

    await sync({});
    expect(tasks()).toEqual([]);
  });

  it("stays quiet for a short sync, and times the next one afresh", async () => {
    await sync({ phone: 10 });
    await wait(DEVICE_SYNC_TOAST_DELAY_MS - 100);
    await sync({});
    await sync({ phone: 0 });
    await wait(DEVICE_SYNC_TOAST_DELAY_MS - 100);
    expect(tasks()).toEqual([]);
    await wait(100);
    expect(tasks()).toHaveLength(1);
  });

  it("shows each device's own toast, again for a later sync", async () => {
    await sync({ phone: 10, tablet: 20 });
    await wait(DEVICE_SYNC_TOAST_DELAY_MS);
    expect(tasks().map((task) => task.detail)).toEqual(["Phone", "Tablet"]);

    await sync({ tablet: 30 });
    expect(tasks().map((task) => task.detail)).toEqual(["Tablet"]);

    await sync({ phone: 5, tablet: 40 });
    await wait(DEVICE_SYNC_TOAST_DELAY_MS);
    expect(tasks().map((task) => task.detail)).toEqual(["Tablet", "Phone"]);
  });

  it("takes its toasts down when stopped", async () => {
    await sync({ phone: 10 });
    await wait(DEVICE_SYNC_TOAST_DELAY_MS);
    stop();
    await wait(0);
    expect(tasks()).toEqual([]);
  });
});
