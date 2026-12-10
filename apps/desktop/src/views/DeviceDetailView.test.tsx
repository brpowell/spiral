import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  resetConnectedDevicesForTests,
  useConnectedDevicesStore,
} from "@/store/useConnectedDevicesStore";
import { useNavigationStore } from "@/store/useNavigationStore";
import {
  resetPairedDevicesForTests,
  usePairedDevicesStore,
} from "@/store/usePairedDevicesStore";
import { getDeviceDownloads } from "@/lib/tauri";
import type { PairedDevice } from "@/types/libraryHost";
import { DeviceDetailView } from "./DeviceDetailView";

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn().mockResolvedValue(() => {}),
}));

vi.mock("@/lib/tauri", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/tauri")>()),
  getConnectedDevices: vi.fn(() => new Promise(() => {})),
  getDeviceDownloads: vi.fn(() => new Promise(() => {})),
  listPairedDevices: vi.fn(() => new Promise(() => {})),
}));

const phone: PairedDevice = {
  id: "phone",
  name: "Kitchen iPhone",
  pairedAtMs: Date.UTC(2026, 2, 3, 12),
  lastSeenAtMs: Date.UTC(2026, 10, 20, 12),
  lastSyncedAtMs: Date.UTC(2026, 10, 20, 11, 30),
  lastSyncedRev: 5,
  supportsDownloads: false,
  freeBytes: null,
  totalBytes: null,
};

function showDevices(devices: PairedDevice[], connected: string[] = ["phone"]) {
  usePairedDevicesStore.setState({ devices, loaded: true });
  useConnectedDevicesStore.setState({
    connected: new Set(connected),
    loaded: true,
  });
}

describe("DeviceDetailView", () => {
  beforeEach(() => {
    useNavigationStore.getState().openDevice("phone");
  });

  afterEach(() => {
    resetPairedDevicesForTests();
    resetConnectedDevicesForTests();
    useNavigationStore.getState().setView("library");
  });

  it("shows how far along a sync is until it ends", () => {
    showDevices([{ ...phone, lastSyncedAtMs: Date.now() }]);
    render(<DeviceDetailView deviceId="phone" />);
    const sync = (syncing: Record<string, number>) =>
      act(() => useConnectedDevicesStore.setState({ syncing }));
    sync({ phone: 0 });
    expect(screen.getByText("Syncing… 0%")).toBeInTheDocument();
    expect(screen.queryByText(/^Last synced/)).toBeNull();
    sync({ phone: 42, tablet: 80 });
    expect(screen.getByText("Syncing… 42%")).toBeInTheDocument();
    sync({ tablet: 80 });
    expect(screen.queryByText(/Syncing/)).toBeNull();
    expect(screen.getByText("Last synced just now")).toBeInTheDocument();
  });

  it("shows the device's name and when it last synced", () => {
    showDevices([
      { ...phone, lastSyncedAtMs: Date.now() - 2 * 60 * 60 * 1000 },
    ]);
    render(<DeviceDetailView deviceId="phone" />);
    expect(
      screen.getByRole("heading", { level: 1, name: "Kitchen iPhone" }),
    ).toBeInTheDocument();
    expect(screen.queryByText("Connected")).toBeNull();
    expect(screen.getByText("Last synced 2 hours ago")).toBeInTheDocument();
    expect(screen.queryByText(/^Paired/)).toBeNull();
  });

  it("says when a device hasn't synced since pairing", () => {
    showDevices([{ ...phone, lastSyncedAtMs: null, lastSyncedRev: null }]);
    render(<DeviceDetailView deviceId="phone" />);
    expect(screen.getByText("Not synced yet")).toBeInTheDocument();
  });

  it("says when a device doesn't support downloads", () => {
    showDevices([phone]);
    render(<DeviceDetailView deviceId="phone" />);
    expect(
      screen.getByText("This device doesn't support downloads."),
    ).toBeInTheDocument();
    expect(screen.queryByRole("switch")).toBeNull();
  });

  it("waits for a device that hasn't connected since pairing", () => {
    showDevices([{ ...phone, lastSyncedAtMs: null, lastSyncedRev: null }]);
    render(<DeviceDetailView deviceId="phone" />);
    expect(
      screen.getByText(
        "Waiting for Kitchen iPhone to connect. Downloads show here once it does.",
      ),
    ).toBeInTheDocument();
    expect(
      screen.queryByText("This device doesn't support downloads."),
    ).toBeNull();
  });

  it("shows downloads for a device that supports them", () => {
    showDevices([{ ...phone, supportsDownloads: true }]);
    render(<DeviceDetailView deviceId="phone" />);
    expect(
      screen.queryByText("This device doesn't support downloads."),
    ).toBeNull();
    expect(getDeviceDownloads).toHaveBeenCalledWith(
      "phone",
      expect.objectContaining({ status: null }),
    );
  });

  it("shows the device's storage once its downloads load", async () => {
    vi.mocked(getDeviceDownloads).mockResolvedValueOnce({
      auto: false,
      counts: {
        downloaded: 1,
        queued: 0,
        removing: 0,
        outOfDate: 0,
        notDownloaded: 0,
      },
      total: 1,
      pages: [
        {
          offset: 0,
          tracks: [
            {
              id: "a",
              title: "Song",
              artist: null,
              album: null,
              fileSize: 8_000_000_000,
              status: "downloaded",
            },
          ],
        },
      ],
      switchOn: {
        tracks: 0,
        bytes: 0,
      },
    });
    showDevices([
      {
        ...phone,
        supportsDownloads: true,
        totalBytes: 128_000_000_000,
        freeBytes: 20_000_000_000,
      },
    ]);
    render(<DeviceDetailView deviceId="phone" />);
    expect(
      await screen.findByRole("list", { name: "Device storage" }),
    ).toHaveTextContent("Spiral 8 GBOther 100 GBFree 20 GB");
  });

  it("opens the settings dialog", async () => {
    showDevices([{ ...phone, supportsDownloads: true }]);
    render(<DeviceDetailView deviceId="phone" />);
    expect(screen.queryByRole("dialog")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Edit Settings" }));
    expect(
      await screen.findByRole("dialog", { name: "Device settings" }),
    ).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Unpair" })).toBeNull();
  });

  it("has no settings for a device that can't store downloads", () => {
    showDevices([phone]);
    render(<DeviceDetailView deviceId="phone" />);
    expect(screen.queryByRole("button", { name: "Edit Settings" })).toBeNull();
  });

  it("asks before unpairing, from the more menu", async () => {
    showDevices([phone]);
    render(<DeviceDetailView deviceId="phone" />);
    fireEvent.click(
      screen.getByRole("button", { name: "More device actions" }),
    );
    fireEvent.click(await screen.findByRole("menuitem", { name: "Unpair" }));
    expect(
      await screen.findByRole("dialog", { name: "Unpair this device?" }),
    ).toBeInTheDocument();
  });

  it("closes when the device is revoked", () => {
    showDevices([phone]);
    render(<DeviceDetailView deviceId="phone" />);
    act(() => usePairedDevicesStore.setState({ devices: [] }));
    expect(useNavigationStore.getState().deviceId).toBeNull();
  });

  it("closes when the device disconnects", () => {
    showDevices([phone]);
    render(<DeviceDetailView deviceId="phone" />);
    expect(useNavigationStore.getState().deviceId).toBe("phone");
    act(() => useConnectedDevicesStore.setState({ connected: new Set() }));
    expect(useNavigationStore.getState().deviceId).toBeNull();
  });

  it("waits for presence before deciding the device is disconnected", () => {
    usePairedDevicesStore.setState({ devices: [phone], loaded: true });
    render(<DeviceDetailView deviceId="phone" />);
    expect(useNavigationStore.getState().deviceId).toBe("phone");
  });

  it("waits for the list before deciding the device is gone", () => {
    render(<DeviceDetailView deviceId="phone" />);
    expect(useNavigationStore.getState().deviceId).toBe("phone");
  });
});
