import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { LibraryHostStatus, PairedDevice } from "@/types/libraryHost";
import { resetConnectedDevicesForTests } from "@/store/useConnectedDevicesStore";
import {
  closeConnectDevice,
  useConnectDeviceStore,
} from "@/store/useConnectDeviceStore";
import { ConnectDeviceDialog } from "@/components/ConnectDeviceDialog/ConnectDeviceDialog";
import { DevicesSection } from "./DevicesSection";

const tauri = vi.hoisted(() => ({
  getLibraryHostStatus: vi.fn(),
  setLibraryHostEnabled: vi.fn(),
  listPairedDevices: vi.fn(),
  revokePairedDevice: vi.fn(),
  openPairingWindow: vi.fn(),
  closePairingWindow: vi.fn(),
  answerPairingRequest: vi.fn(),
  getConnectedDevices: vi.fn(),
  LIBRARY_HOST_STATUS_EVENT: "library-host://status",
  LIBRARY_HOST_DEVICES_EVENT: "library-host://devices",
  PAIRING_WINDOW_EVENT: "library-host://pairing",
  PAIRING_REQUEST_EVENT: "library-host://pairing-request",
  LIBRARY_HOST_PRESENCE_EVENT: "library-host://presence",
}));

const events = vi.hoisted(() => ({
  handlers: new Map<string, (event: { payload: unknown }) => void>(),
}));

const toasts = vi.hoisted(() => ({
  showDevicePairedToast: vi.fn(),
  showDeviceHostFailedToast: vi.fn(),
  showDeviceReconnectedToast: vi.fn(),
}));

vi.mock("@/lib/tauri", () => tauri);
vi.mock("@/lib/devices/deviceToasts", () => toasts);
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(
    (name: string, handler: (event: { payload: unknown }) => void) => {
      events.handlers.set(name, handler);
      return Promise.resolve(() => events.handlers.delete(name));
    },
  ),
}));

const off: LibraryHostStatus = {
  enabled: false,
  running: false,
  port: null,
  addresses: [],
  error: null,
};

const running: LibraryHostStatus = {
  enabled: true,
  running: true,
  port: 47474,
  addresses: ["192.168.1.20", "fd00::20"],
  error: null,
};

const phone: PairedDevice = {
  id: "dev-1",
  name: "Bryan's iPhone",
  pairedAtMs: Date.UTC(2026, 2, 3, 12, 0),
  lastSeenAtMs: Date.UTC(2026, 2, 4, 12, 0),
  lastSyncedAtMs: null,
  lastSyncedRev: null,
  supportsDownloads: false,
  freeBytes: null,
  totalBytes: null,
  shape: null,
};

/** Paired, but it never connected since. */
const neverSeen: PairedDevice = {
  id: "dev-2",
  name: "<b>iPad</b>",
  pairedAtMs: Date.UTC(2026, 2, 5, 12, 0),
  lastSeenAtMs: null,
  lastSyncedAtMs: null,
  lastSyncedRev: null,
  supportsDownloads: false,
  freeBytes: null,
  totalBytes: null,
  shape: null,
};

function emitStatus(status: LibraryHostStatus) {
  const handler = events.handlers.get("library-host://status");
  if (!handler) throw new Error("not listening for status");
  act(() => handler({ payload: status }));
}

/** The app-wide dialog, as `App` mounts it beside Preferences. */
function AppConnectDeviceDialog() {
  const open = useConnectDeviceStore((state) => state.open);
  return (
    <ConnectDeviceDialog
      open={open}
      onClose={closeConnectDevice}
      onDevicesChanged={() => {}}
    />
  );
}

async function renderSection() {
  render(
    <>
      <DevicesSection />
      <AppConnectDeviceDialog />
    </>,
  );
  // Loaded once the switch is usable.
  await waitFor(() =>
    expect(
      screen.getByRole("switch", {
        name: "Allow devices on the same network to connect",
      }),
    ).not.toBeDisabled(),
  );
  return screen.getByRole("switch", {
    name: "Allow devices on the same network to connect",
  });
}

describe("DevicesSection", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    events.handlers.clear();
    tauri.getLibraryHostStatus.mockResolvedValue(off);
    tauri.listPairedDevices.mockResolvedValue([]);
    tauri.revokePairedDevice.mockResolvedValue(true);
    tauri.getConnectedDevices.mockResolvedValue({
      connected: [],
      syncing: {},
      downloading: {},
    });
    resetConnectedDevicesForTests();
    closeConnectDevice();
  });

  it("is off by default, with only the switch to say so", async () => {
    const toggle = await renderSection();
    expect(toggle).not.toBeChecked();
    expect(screen.queryByText("Starting…")).not.toBeInTheDocument();
    expect(screen.queryByText(/Turn this on/)).not.toBeInTheDocument();
    // With nothing paired, there is no list at all.
    expect(screen.queryByText("Paired devices")).not.toBeInTheDocument();
    // Connecting a device needs the host running.
    expect(
      screen.getByRole("button", { name: "Connect a device…" }),
    ).toBeDisabled();
    // One button for new and paired devices alike.
    expect(screen.queryByRole("button", { name: /Reconnect/ })).toBeNull();
  });

  it("turns the host on without listing its port or addresses", async () => {
    tauri.setLibraryHostEnabled.mockResolvedValue(running);
    const toggle = await renderSection();

    fireEvent.click(toggle);
    expect(tauri.setLibraryHostEnabled).toHaveBeenCalledWith(true);
    await waitFor(() => expect(toggle).toBeChecked());
    expect(
      screen.getByRole("button", { name: "Connect a device…" }),
    ).toBeEnabled();
    expect(screen.queryByText(/47474/)).not.toBeInTheDocument();
    expect(screen.queryByText("192.168.1.20")).not.toBeInTheDocument();
    expect(screen.queryByText("Starting…")).not.toBeInTheDocument();
  });

  it("turns the host off", async () => {
    tauri.getLibraryHostStatus.mockResolvedValue(running);
    tauri.setLibraryHostEnabled.mockResolvedValue({
      ...off,
      port: 47474,
    });
    const toggle = await renderSection();
    expect(toggle).toBeChecked();

    fireEvent.click(toggle);
    expect(tauri.setLibraryHostEnabled).toHaveBeenCalledWith(false);
    await waitFor(() => expect(toggle).not.toBeChecked());
    expect(screen.queryByText("Starting…")).not.toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "Connect a device…" }),
    ).toBeDisabled();
  });

  it("says why the host isn't running in a toast, not inline", async () => {
    const portInUse = { kind: "portInUse", port: 47474 } as const;
    tauri.getLibraryHostStatus.mockResolvedValue({
      ...off,
      enabled: true,
      port: 47474,
      error: portInUse,
    });
    const toggle = await renderSection();
    expect(toggle).toBeChecked();
    await waitFor(() =>
      expect(toasts.showDeviceHostFailedToast).toHaveBeenCalledWith(portInUse),
    );
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(screen.queryByText("Starting…")).not.toBeInTheDocument();
  });

  it("says it is starting in the switch's description", async () => {
    await renderSection();
    const description =
      "Sync and stream your library to other Spiral clients that you authorize.";
    expect(screen.getByText(description)).toBeInTheDocument();

    emitStatus({ ...off, enabled: true });
    expect(screen.getByText("Starting…")).toHaveClass("field__description");
    expect(screen.queryByText(description)).not.toBeInTheDocument();

    emitStatus(running);
    expect(screen.queryByText("Starting…")).not.toBeInTheDocument();
    expect(screen.getByText(description)).toBeInTheDocument();
  });

  it("follows status events", async () => {
    await renderSection();
    emitStatus(running);
    expect(
      screen.getByRole("button", { name: "Connect a device…" }),
    ).toBeEnabled();

    emitStatus({
      ...off,
      enabled: true,
      error: {
        kind: "libraryMissing",
        path: "/Music/Spiral/Library.db",
      },
    });
    const missing = {
      kind: "libraryMissing",
      path: "/Music/Spiral/Library.db",
    } as const;
    expect(toasts.showDeviceHostFailedToast).toHaveBeenCalledTimes(1);
    expect(toasts.showDeviceHostFailedToast).toHaveBeenCalledWith(missing);
    // Each status change reloads the device list too.
    await waitFor(() =>
      expect(tauri.listPairedDevices).toHaveBeenCalledTimes(3),
    );

    // The same error again doesn't toast again.
    emitStatus({ ...off, enabled: true, error: missing });
    expect(toasts.showDeviceHostFailedToast).toHaveBeenCalledTimes(1);
  });

  it("adds a device while the host runs, then shows it seen when paired", async () => {
    tauri.getLibraryHostStatus.mockResolvedValue(running);
    tauri.openPairingWindow.mockResolvedValue({
      generation: 1,
      uri: "spiral://pair?v=1",
      qr: {
        size: 21,
        modules: new Array(441).fill(false),
        logo: { x: 8, y: 8, size: 5 },
      },
      expiresInMs: 120_000,
    });
    tauri.closePairingWindow.mockResolvedValue(true);
    await renderSection();
    const add = screen.getByRole("button", { name: "Connect a device…" });
    expect(add).toBeEnabled();
    fireEvent.click(add);
    expect(
      await screen.findByRole("img", { name: "Connection code" }),
    ).toBeInTheDocument();

    // The device pairs; the host says the list changed, and it reloads.
    tauri.listPairedDevices.mockResolvedValue([neverSeen]);
    const handler = events.handlers.get("library-host://pairing");
    act(() =>
      handler?.({
        payload: { generation: 1, state: "closed", reason: "paired" },
      }),
    );
    act(() =>
      events.handlers.get("library-host://devices")?.({ payload: null }),
    );
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    const list = await screen.findByRole("list", { name: "Paired devices" });
    expect(list).toHaveTextContent(/Last seen Mar 5, 2026/);
    expect(list).not.toHaveTextContent(/Paired|Never seen/);
  });

  it("lists devices with their times, as plain text", async () => {
    tauri.listPairedDevices.mockResolvedValue([phone, neverSeen]);
    await renderSection();
    const list = await screen.findByRole("list", { name: "Paired devices" });
    const rows = within(list).getAllByRole("listitem");
    expect(rows).toHaveLength(2);
    // By name: "<b>iPad</b>" sorts before "Bryan's iPhone".

    expect(within(rows[1]).getByText("Bryan's iPhone")).toBeInTheDocument();
    // Long names are cut with an ellipsis; the full name is in the tooltip.
    expect(within(rows[1]).getByText("Bryan's iPhone")).toHaveAttribute(
      "title",
      "Bryan's iPhone",
    );
    // Only when it was last seen, not when it paired.
    expect(rows[1]).toHaveTextContent(/Last seen Mar 4, 2026/);
    expect(rows[1]).not.toHaveTextContent(/Paired/);

    // A name that looks like markup is shown as typed.
    expect(within(rows[0]).getByText("<b>iPad</b>")).toBeInTheDocument();
    expect(rows[0].querySelector("b")).toBeNull();
    // Not connected since pairing: last seen when it paired.
    expect(rows[0]).toHaveTextContent(/Last seen Mar 5, 2026/);
  });

  it("lights up a connected device and says so", async () => {
    tauri.listPairedDevices.mockResolvedValue([phone, neverSeen]);
    tauri.getConnectedDevices.mockResolvedValue({
      connected: ["dev-1"],
      syncing: {},
      downloading: {},
    });
    await renderSection();
    const list = await screen.findByRole("list", { name: "Paired devices" });
    const [ipadRow, phoneRow] = within(list).getAllByRole("listitem");

    await waitFor(() => expect(phoneRow).toHaveTextContent("Connected now"));
    expect(phoneRow).not.toHaveTextContent(/Last seen/);
    expect(
      within(phoneRow).getByTestId("device-connected-light"),
    ).toBeInTheDocument();
    expect(ipadRow).toHaveTextContent(/Last seen/);
    expect(
      within(ipadRow).queryByTestId("device-connected-light"),
    ).not.toBeInTheDocument();

    // It leaves: the light goes, and the list reloads for its last-seen time.
    const loads = tauri.listPairedDevices.mock.calls.length;
    const handler = events.handlers.get("library-host://presence");
    if (!handler) throw new Error("not listening for presence");
    act(() =>
      handler({ payload: { connected: [], syncing: {}, downloading: {} } }),
    );
    expect(phoneRow).toHaveTextContent(/Last seen Mar 4, 2026/);
    expect(
      within(phoneRow).queryByTestId("device-connected-light"),
    ).not.toBeInTheDocument();
    await waitFor(() =>
      expect(tauri.listPairedDevices.mock.calls.length).toBe(loads + 1),
    );
  });

  it("closes Connect a device when a paired device reconnects with its code", async () => {
    tauri.getLibraryHostStatus.mockResolvedValue(running);
    tauri.listPairedDevices.mockResolvedValue([phone, neverSeen]);
    tauri.openPairingWindow.mockResolvedValue({
      generation: 1,
      uri: "spiral://pair?v=1",
      qr: {
        size: 21,
        modules: new Array(441).fill(false),
        logo: { x: 8, y: 8, size: 5 },
      },
      expiresInMs: 120_000,
    });
    tauri.closePairingWindow.mockResolvedValue(true);
    await renderSection();
    fireEvent.click(screen.getByRole("button", { name: "Connect a device…" }));
    await screen.findByRole("img", { name: "Connection code" });

    // The phone scans the code, connected already or not: the host closes
    // the code as reconnected and names it. Nothing new is paired.
    const handler = events.handlers.get("library-host://pairing");
    act(() =>
      handler?.({
        payload: {
          generation: 1,
          state: "closed",
          reason: "reconnected",
          deviceId: "dev-1",
        },
      }),
    );
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );
    await waitFor(() =>
      expect(toasts.showDeviceReconnectedToast).toHaveBeenCalledWith(
        "Bryan's iPhone",
      ),
    );
    expect(toasts.showDevicePairedToast).not.toHaveBeenCalled();
  });

  it("reloads the list when a device unpairs itself", async () => {
    tauri.listPairedDevices.mockResolvedValue([phone, neverSeen]);
    await renderSection();
    expect(await screen.findByText("<b>iPad</b>")).toBeInTheDocument();
    tauri.listPairedDevices.mockResolvedValue([phone]);
    const handler = events.handlers.get("library-host://devices");
    if (!handler) throw new Error("not listening for devices");
    act(() => handler({ payload: null }));
    await waitFor(() =>
      expect(screen.queryByText("<b>iPad</b>")).not.toBeInTheDocument(),
    );
  });

  it("revokes a device only after it is confirmed", async () => {
    tauri.listPairedDevices.mockResolvedValue([phone, neverSeen]);
    await renderSection();
    fireEvent.click(
      await screen.findByRole("button", { name: "Unpair Bryan's iPhone" }),
    );
    const dialog = await screen.findByRole("dialog");
    expect(dialog).toHaveTextContent(
      "Bryan's iPhone will no longer be able to connect.",
    );
    // The name is isolated and cut to one line, as plain text.
    const name = within(dialog).getByTestId("device-name");
    expect(name.tagName).toBe("BDI");
    expect(name).toHaveClass("device-name--truncate");
    expect(name).toHaveAttribute("title", "Bryan's iPhone");

    // Cancel revokes nothing.
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );
    expect(tauri.revokePairedDevice).not.toHaveBeenCalled();

    fireEvent.click(
      screen.getByRole("button", { name: "Unpair Bryan's iPhone" }),
    );
    tauri.listPairedDevices.mockResolvedValue([neverSeen]);
    fireEvent.click(
      within(await screen.findByRole("dialog")).getByRole("button", {
        name: "Unpair",
      }),
    );
    await waitFor(() =>
      expect(tauri.revokePairedDevice).toHaveBeenCalledWith("dev-1"),
    );
    await waitFor(() =>
      expect(screen.queryByText("Bryan's iPhone")).not.toBeInTheDocument(),
    );
    expect(screen.getByText("<b>iPad</b>")).toBeInTheDocument();
  });

  it("explains a device list it can't open", async () => {
    tauri.listPairedDevices.mockRejectedValue({
      kind: "devicesInUse",
      path: "/x/devices.db",
    });
    await renderSection();
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Another program has Spiral's paired devices open.",
    );
  });
});
