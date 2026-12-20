import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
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
    // The same error again doesn't toast again.
    emitStatus({ ...off, enabled: true, error: missing });
    expect(toasts.showDeviceHostFailedToast).toHaveBeenCalledTimes(1);
  });

  it("connects a device while the host runs", async () => {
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

    // The device pairs: the code closes, and no list appears here.
    tauri.listPairedDevices.mockResolvedValue([neverSeen]);
    const handler = events.handlers.get("library-host://pairing");
    act(() =>
      handler?.({
        payload: { generation: 1, state: "closed", reason: "paired" },
      }),
    );
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );
    expect(screen.queryByRole("list")).not.toBeInTheDocument();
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

  it("explains a host status it can't read", async () => {
    tauri.getLibraryHostStatus.mockRejectedValue({
      kind: "devicesInUse",
      path: "/x/devices.db",
    });
    render(<DevicesSection />);
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Another program has Spiral's paired devices open.",
    );
  });

  it("lists no paired devices: each is managed from its own page", async () => {
    tauri.listPairedDevices.mockResolvedValue([phone, neverSeen]);
    await renderSection();
    expect(screen.queryByRole("list")).not.toBeInTheDocument();
    expect(screen.queryByText("Bryan's iPhone")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Unpair/ })).toBeNull();
  });
});
