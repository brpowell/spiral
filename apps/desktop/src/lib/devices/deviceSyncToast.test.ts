// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useBackgroundTasksStore } from "@/store/useBackgroundTasksStore";
import { useConnectedDevicesStore } from "@/store/useConnectedDevicesStore";
import { usePairedDevicesStore } from "@/store/usePairedDevicesStore";
import type { PairedDevice } from "@/types/libraryHost";
import { startDeviceSyncToasts } from "./deviceSyncToast";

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

  it("shows a sync's progress from its start until it ends", async () => {
    await sync({ phone: 10 });
    expect(tasks()).toMatchObject([
      {
        label: "Syncing device…",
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

  it("shows at once when a sync starts, and for the next one too", async () => {
    useConnectedDevicesStore.setState({ syncing: { phone: 0 } });
    expect(tasks()).toHaveLength(1);
    await sync({});
    expect(tasks()).toEqual([]);
    await sync({ phone: 0 });
    expect(tasks()).toHaveLength(1);
  });

  it("shows each device's own toast, again for a later sync", async () => {
    await sync({ phone: 10, tablet: 20 });
    expect(tasks().map((task) => task.detail)).toEqual(["Phone", "Tablet"]);

    await sync({ tablet: 30 });
    expect(tasks().map((task) => task.detail)).toEqual(["Tablet"]);

    await sync({ phone: 5, tablet: 40 });
    expect(tasks().map((task) => task.detail)).toEqual(["Tablet", "Phone"]);
  });

  it("takes its toasts down when stopped", async () => {
    await sync({ phone: 10 });
    stop();
    await wait(0);
    expect(tasks()).toEqual([]);
  });
});
