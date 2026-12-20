import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  resetConnectedDevicesForTests,
  useConnectedDevicesStore,
} from "@/store/useConnectedDevicesStore";
import { resetDevicesAvailableForTests } from "@/store/useDevicesAvailableStore";
import { useItemUpdatesStore } from "@/store/useItemUpdatesStore";
import { useNavigationStore } from "@/store/useNavigationStore";
import { resetPairedDevicesForTests } from "@/store/usePairedDevicesStore";
import { usePlaylistStore } from "@/store/usePlaylistStore";
import {
  getConnectedDevices,
  getDevicesAvailable,
  listPairedDevices,
} from "@/lib/tauri";
import type { Playlist } from "@/types/playlist";
import { Sidebar } from "./Sidebar";

const { openAppearanceWindow } = vi.hoisted(() => ({
  openAppearanceWindow: vi.fn().mockResolvedValue(undefined),
}));

vi.mock("@/lib/windows/appearanceWindow", () => ({ openAppearanceWindow }));

const devices = vi.hoisted(() => ({
  available: false,
  connected: [] as string[],
  paired: [] as {
    id: string;
    name: string;
    pairedAtMs: number;
    lastSeenAtMs: number | null;
  }[],
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn().mockResolvedValue(() => {}),
}));

vi.mock("@/lib/tauri", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/tauri")>()),
  getDevicesAvailable: vi.fn(async () => devices.available),
  getConnectedDevices: vi.fn(async () => ({
    connected: devices.connected,
    syncing: {},
    downloading: {},
  })),
  listPairedDevices: vi.fn(async () => devices.paired),
}));

const openPlaylistEditor = vi.fn();

function setup(playlists: Playlist[] = []) {
  usePlaylistStore.setState({ playlists, openPlaylistEditor });
  render(<Sidebar />);
}

const playlist: Playlist = {
  id: "1",
  title: "Road Trip",
  description: null,
  dateCreated: "2026-01-01",
  lastUsedAt: "2026-01-01",
  trackIds: [],
  imageMode: "generated",
  customImagePath: null,
  coverBackground: null,
  coverBackgroundEnd: null,
  coverIcon: null,
};

describe("Sidebar", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    devices.available = false;
    devices.connected = [];
    devices.paired = [];
  });

  afterEach(() => {
    resetDevicesAvailableForTests();
    resetConnectedDevicesForTests();
    resetPairedDevicesForTests();
  });

  it("lists paired devices under Devices and opens their page", async () => {
    devices.available = true;
    devices.paired = [
      { id: "b", name: "Phone", pairedAtMs: 2, lastSeenAtMs: 2 },
      { id: "a", name: "Away iPad", pairedAtMs: 1, lastSeenAtMs: 1 },
      { id: "c", name: "Laptop", pairedAtMs: 3, lastSeenAtMs: 3 },
    ];
    devices.connected = ["b", "c"];
    useNavigationStore.getState().setView("albums");
    setup();

    const section = await screen.findByRole("region", { name: "Devices" });
    await waitFor(() =>
      expect(
        within(section)
          .getAllByRole("button")
          .map((button) => button.textContent),
      ).toEqual(["Away iPad", "Laptop", "Phone"]),
    );
    const phone = within(section).getByRole("button", { name: /Phone/ });
    fireEvent.click(phone);
    expect(useNavigationStore.getState().deviceId).toBe("b");
    expect(phone).toHaveAttribute("aria-current", "page");
    expect(screen.getByRole("button", { name: "Albums" })).not.toHaveAttribute(
      "aria-current",
    );
    useNavigationStore.getState().setView("library");
  });

  it("lights up the connected devices and keeps those that leave", async () => {
    devices.available = true;
    devices.paired = [
      { id: "b", name: "Phone", pairedAtMs: 2, lastSeenAtMs: 2 },
      { id: "a", name: "Away iPad", pairedAtMs: 1, lastSeenAtMs: 1 },
    ];
    devices.connected = ["b"];
    setup();

    const phone = await screen.findByRole("button", { name: /Phone/ });
    expect(
      await within(phone).findByRole("img", { name: "Connected" }),
    ).toBeInTheDocument();
    const away = screen.getByRole("button", { name: "Away iPad" });
    expect(within(away).queryByRole("img", { name: "Connected" })).toBeNull();

    act(() => useConnectedDevicesStore.setState({ connected: new Set() }));
    expect(phone).toBeInTheDocument();
    expect(within(phone).queryByRole("img", { name: "Connected" })).toBeNull();
  });

  it("turns the light into a syncing arrow while the device syncs", async () => {
    devices.available = true;
    devices.paired = [
      { id: "b", name: "Phone", pairedAtMs: 2, lastSeenAtMs: 2 },
    ];
    devices.connected = ["b"];
    setup();

    const phone = await screen.findByRole("button", { name: /Phone/ });
    await within(phone).findByRole("img", { name: "Connected" });
    act(() => useConnectedDevicesStore.setState({ syncing: { b: 40 } }));
    expect(
      within(phone).getByRole("img", { name: "Syncing…" }),
    ).toBeInTheDocument();
    expect(within(phone).queryByRole("img", { name: "Connected" })).toBeNull();

    act(() => useConnectedDevicesStore.setState({ syncing: {} }));
    expect(within(phone).queryByRole("img", { name: "Syncing…" })).toBeNull();
    expect(
      within(phone).getByRole("img", { name: "Connected" }),
    ).toBeInTheDocument();
  });

  it("names a connected device after the first list fails to load", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    devices.available = true;
    devices.paired = [
      { id: "b", name: "Phone", pairedAtMs: 2, lastSeenAtMs: 2 },
    ];
    devices.connected = ["b"];
    vi.mocked(listPairedDevices).mockRejectedValueOnce(new Error("busy"));
    setup();

    const section = await screen.findByRole("region", { name: "Devices" });
    expect(
      await within(section).findByRole("button", { name: /Phone/ }),
    ).toBeInTheDocument();
  });

  it("hides Devices when no device is paired", async () => {
    devices.available = true;
    setup();
    await waitFor(() =>
      expect(vi.mocked(listPairedDevices)).toHaveBeenCalled(),
    );
    expect(screen.queryByRole("region", { name: "Devices" })).toBeNull();
  });

  it("never asks for devices in a build without them", async () => {
    devices.connected = ["a"];
    setup();
    await waitFor(() =>
      expect(vi.mocked(getDevicesAvailable)).toHaveBeenCalled(),
    );
    expect(vi.mocked(getConnectedDevices)).not.toHaveBeenCalled();
    expect(vi.mocked(listPairedDevices)).not.toHaveBeenCalled();
  });

  it("lists Studio after the library views and pins More below the scroll area", () => {
    setup();
    const labels = within(screen.getByRole("navigation"))
      .getAllByRole("listitem")
      .map((item) => item.textContent);
    expect(labels).toEqual(["Tracks", "Albums", "Artists", "Genres", "Studio"]);
    const more = screen.getByRole("button", { name: "More" });
    expect(more.closest(".sidebar__footer")).toBeTruthy();
    expect(more.closest(".sidebar__scroll")).toBeNull();
  });

  it("opens Studio from its sidebar item", () => {
    setup();
    fireEvent.click(screen.getByRole("button", { name: "Studio" }));
    expect(openAppearanceWindow).toHaveBeenCalled();
  });

  it("flags pending item updates on the Studio item, not More", () => {
    const pendingUpdates = useItemUpdatesStore.getState().pendingUpdates;
    useItemUpdatesStore.setState({
      pendingUpdates: [{}] as unknown as typeof pendingUpdates,
    });
    setup();
    expect(
      screen.getByRole("button", { name: "Studio, item updates available" }),
    ).toBeTruthy();
    expect(screen.getByRole("button", { name: "More" })).toBeTruthy();
    useItemUpdatesStore.setState({ pendingUpdates });
  });

  it("has no New Playlist button", () => {
    setup();
    expect(screen.queryByRole("button", { name: /New Playlist/ })).toBeNull();
  });

  it("creates a playlist from the Playlists section context menu", () => {
    setup();
    fireEvent.contextMenu(screen.getByRole("region", { name: "Playlists" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "New Playlist…" }));
    expect(openPlaylistEditor).toHaveBeenCalledWith("new");
  });

  it("creates a playlist from a playlist's own context menu", () => {
    setup([playlist]);
    fireEvent.contextMenu(screen.getByText("Road Trip"));
    expect(screen.getByRole("menuitem", { name: "Edit" })).toBeTruthy();
    fireEvent.click(screen.getByRole("menuitem", { name: "New Playlist…" }));
    expect(openPlaylistEditor).toHaveBeenCalledWith("new");
  });
});
