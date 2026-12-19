// @vitest-environment happy-dom
import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ConnectedDevices } from "@/types/libraryHost";

const { mockListen, mockUnlisten, mockGetConnectedDevices, handlers } =
  vi.hoisted(() => ({
    mockListen: vi.fn(),
    mockUnlisten: vi.fn(),
    mockGetConnectedDevices: vi.fn(),
    handlers: new Map<string, (event: { payload: unknown }) => void>(),
  }));

vi.mock("@tauri-apps/api/event", () => ({ listen: mockListen }));

vi.mock("@/lib/tauri", () => ({
  LIBRARY_HOST_PRESENCE_EVENT: "library-host://presence",
  getConnectedDevices: mockGetConnectedDevices,
}));

import {
  resetConnectedDevicesForTests,
  startConnectedDevices,
  useConnectedDevicesStore,
  useDeviceDownloading,
  useIsDeviceConnected,
} from "./useConnectedDevicesStore";

function emit(payload: ConnectedDevices) {
  const handler = handlers.get("library-host://presence");
  if (!handler) throw new Error("not subscribed");
  handler({ payload });
}

function connectedIds() {
  return [...useConnectedDevicesStore.getState().connected].sort();
}

describe("useConnectedDevicesStore", () => {
  beforeEach(() => {
    handlers.clear();
    mockListen.mockImplementation(
      async (name: string, handler: (event: { payload: unknown }) => void) => {
        handlers.set(name, handler);
        return mockUnlisten;
      },
    );
    mockGetConnectedDevices.mockResolvedValue({
      connected: ["phone"],
      syncing: {},
      downloading: {},
    });
  });

  afterEach(() => {
    resetConnectedDevicesForTests();
    vi.clearAllMocks();
  });

  it("loads the current set once and subscribes once", async () => {
    expect(useConnectedDevicesStore.getState().loaded).toBe(false);
    await Promise.all([startConnectedDevices(), startConnectedDevices()]);
    await startConnectedDevices();

    expect(mockListen).toHaveBeenCalledTimes(1);
    expect(mockGetConnectedDevices).toHaveBeenCalledTimes(1);
    expect(useConnectedDevicesStore.getState().loaded).toBe(true);
    expect(connectedIds()).toEqual(["phone"]);
  });

  it("follows presence events, including the empty set on stop", async () => {
    await startConnectedDevices();
    emit({ connected: ["phone", "tablet"], syncing: {}, downloading: {} });
    expect(connectedIds()).toEqual(["phone", "tablet"]);
    emit({ connected: [], syncing: {}, downloading: {} });
    expect(connectedIds()).toEqual([]);
  });

  it("keeps an event that arrives while the load is in flight", async () => {
    let resolveLoad: (value: ConnectedDevices) => void = () => {};
    mockGetConnectedDevices.mockReturnValue(
      new Promise<ConnectedDevices>((resolve) => {
        resolveLoad = resolve;
      }),
    );
    const starting = startConnectedDevices();
    await vi.waitFor(() => expect(handlers.size).toBe(1));
    emit({ connected: ["tablet"], syncing: {}, downloading: {} });
    resolveLoad({ connected: ["phone"], syncing: {}, downloading: {} });
    await starting;
    expect(connectedIds()).toEqual(["tablet"]);
  });

  it("can try again after a failed load, without a second listener", async () => {
    const error = vi.spyOn(console, "error").mockImplementation(() => {});
    mockGetConnectedDevices.mockRejectedValueOnce(new Error("no host"));
    await startConnectedDevices();
    expect(useConnectedDevicesStore.getState().loaded).toBe(false);
    expect(mockUnlisten).toHaveBeenCalledTimes(1);
    expect(error).toHaveBeenCalled();

    await startConnectedDevices();
    expect(mockListen).toHaveBeenCalledTimes(2);
    expect(connectedIds()).toEqual(["phone"]);
    error.mockRestore();
  });

  it("useIsDeviceConnected starts the store and tracks one device", async () => {
    const { result } = renderHook(() => useIsDeviceConnected("tablet"));
    expect(result.current).toBe(false);
    await vi.waitFor(() =>
      expect(useConnectedDevicesStore.getState().loaded).toBe(true),
    );
    act(() => emit({ connected: ["tablet"], syncing: {}, downloading: {} }));
    expect(result.current).toBe(true);
    act(() => emit({ connected: [], syncing: {}, downloading: {} }));
    expect(result.current).toBe(false);
  });

  it("keeps the same set of devices while only a sync moves on", async () => {
    await startConnectedDevices();
    const { connected } = useConnectedDevicesStore.getState();
    emit({ connected: ["phone"], syncing: { phone: 42 }, downloading: {} });
    expect(useConnectedDevicesStore.getState().connected).toBe(connected);
    expect(useConnectedDevicesStore.getState().syncing).toEqual({ phone: 42 });
  });

  it("keeps the same set of downloads until they change", async () => {
    await startConnectedDevices();
    const { result } = renderHook(() => useDeviceDownloading("phone"));
    expect(result.current.size).toBe(0);
    const tell = (percent: number, trackIds: string[]) =>
      act(() =>
        emit({
          connected: ["phone"],
          syncing: { phone: percent },
          downloading: { phone: trackIds },
        }),
      );
    tell(1, ["a"]);
    const first = result.current;
    expect([...first]).toEqual(["a"]);
    tell(2, ["a"]);
    expect(result.current).toBe(first);
    tell(3, ["b"]);
    expect([...result.current]).toEqual(["b"]);
  });
});
