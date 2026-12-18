import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type {
  PairedDevice,
  PairingCloseReason,
  PairingInvite,
  PairingRequestEvent,
  PairingWindowEvent,
} from "@/types/libraryHost";
import { useNavigationStore } from "@/store/useNavigationStore";
import { ConnectDeviceDialog } from "./ConnectDeviceDialog";

const tauri = vi.hoisted(() => ({
  openPairingWindow: vi.fn(),
  closePairingWindow: vi.fn(),
  answerPairingRequest: vi.fn(),
  listPairedDevices: vi.fn(),
  setLibraryHostEnabled: vi.fn(),
  PAIRING_WINDOW_EVENT: "library-host://pairing",
  PAIRING_REQUEST_EVENT: "library-host://pairing-request",
}));

const events = vi.hoisted(() => ({
  handlers: new Map<string, (event: { payload: unknown }) => void>(),
}));

const toast = vi.hoisted(() => ({
  showDevicePairedToast: vi.fn(),
  showDeviceReconnectedToast: vi.fn(),
}));

vi.mock("@/lib/tauri", () => tauri);
vi.mock("@/lib/devices/deviceToasts", () => toast);
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(
    (name: string, handler: (event: { payload: unknown }) => void) => {
      events.handlers.set(name, handler);
      return Promise.resolve(() => events.handlers.delete(name));
    },
  ),
}));

const SECRET = "c2VjcmV0LXNlY3JldC1zZWNyZXQtc2VjcmV0LXNlY3I";

function invite(generation = 3): PairingInvite {
  return {
    generation,
    uri: `spiral://pair?v=1&host=192.168.1.20&port=47474&pin=cGlu&secret=${SECRET}`,
    // A 21-module code with only the corners dark, enough to draw.
    qr: {
      size: 21,
      modules: Array.from({ length: 21 * 21 }, (_, i) => i === 0 || i === 440),
      logo: { x: 8, y: 8, size: 5 },
    },
    expiresInMs: 120_000,
  };
}

function emitWindow(event: PairingWindowEvent) {
  const handler = events.handlers.get("library-host://pairing");
  if (!handler) throw new Error("not listening for the window");
  act(() => handler({ payload: event }));
}

function closeWindow(
  reason: PairingCloseReason,
  generation = 3,
  deviceId: string | null = null,
) {
  emitWindow({ generation, state: "closed", reason, deviceId });
}

function emitRequest(event: PairingRequestEvent) {
  const handler = events.handlers.get("library-host://pairing-request");
  if (!handler) throw new Error("not listening for requests");
  act(() => handler({ payload: event }));
}

const phone: PairedDevice = {
  id: "dev-1",
  name: "Bryan's iPhone",
  pairedAtMs: 0,
  lastSeenAtMs: null,
  lastSyncedAtMs: null,
  lastSyncedRev: null,
  supportsDownloads: false,
  freeBytes: null,
  totalBytes: null,
  shape: null,
};

/** Closes that leave a result; the rest go back to step 1 or close. */
type Stays = Exclude<
  PairingCloseReason,
  | "paired"
  | "reconnected"
  | "expired"
  | "notConfirmed"
  | "deviceLeft"
  | "declined"
  | "contested"
>;

/** The numbered steps, in order. */
function steps() {
  return [...document.querySelectorAll<HTMLElement>(".connect-device__step")];
}

async function renderDialog() {
  const onClose = vi.fn();
  const onDevicesChanged = vi.fn();
  const view = render(
    <ConnectDeviceDialog
      open
      onClose={onClose}
      onDevicesChanged={onDevicesChanged}
    />,
  );
  await screen.findByRole("img", { name: "Connection code" });
  await waitFor(() => expect(events.handlers.size).toBe(2));
  return { ...view, onClose, onDevicesChanged };
}

describe("ConnectDeviceDialog", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    events.handlers.clear();
    tauri.openPairingWindow.mockResolvedValue(invite());
    tauri.closePairingWindow.mockResolvedValue(true);
    tauri.answerPairingRequest.mockResolvedValue(true);
    tauri.listPairedDevices.mockResolvedValue([phone]);
    useNavigationStore.getState().closeDevice();
  });

  afterEach(() => {
    vi.useRealTimers();
    useNavigationStore.getState().closeDevice();
  });

  it("opens the window and shows its QR code, without a countdown", async () => {
    await renderDialog();
    expect(tauri.openPairingWindow).toHaveBeenCalledTimes(1);
    // How it's drawn is HostQrCode's business.
    expect(
      screen.getByRole("img", { name: "Connection code" }),
    ).toBeInTheDocument();
    expect(screen.queryByRole("timer")).not.toBeInTheDocument();
  });

  it("shows the empty code card while it makes the code, then draws the code in", async () => {
    let resolve: (value: PairingInvite) => void = () => {};
    tauri.openPairingWindow.mockReturnValue(
      new Promise<PairingInvite>((r) => (resolve = r)),
    );
    render(
      <ConnectDeviceDialog open onClose={vi.fn()} onDevicesChanged={vi.fn()} />,
    );
    expect(screen.getByRole("status")).toHaveTextContent("Making a code…");
    expect(document.querySelector(".host-qr--waiting")).toBeTruthy();
    expect(screen.getByText(/^Open Spiral on your phone/)).toBeInTheDocument();
    expect(
      screen.queryByRole("img", { name: "Connection code" }),
    ).not.toBeInTheDocument();

    await act(async () => resolve(invite()));
    // The code waits for the dialog to finish opening, then draws in.
    expect(document.querySelector(".host-qr--waiting")).toBeTruthy();
    expect(
      await screen.findByRole("img", { name: "Connection code" }),
    ).toBeInTheDocument();
    expect(document.querySelector(".host-qr--waiting")).toBeNull();
    expect(screen.queryByRole("status")).not.toBeInTheDocument();
  });

  it("replaces an expired code with a new one, keeping the old one up meanwhile", async () => {
    const { onClose } = await renderDialog();
    const old = screen.getByRole("img", { name: "Connection code" });
    let resolve: (value: PairingInvite) => void = () => {};
    tauri.openPairingWindow.mockReturnValue(
      new Promise<PairingInvite>((r) => (resolve = r)),
    );
    closeWindow("expired");
    expect(tauri.openPairingWindow).toHaveBeenCalledTimes(2);
    expect(screen.getByRole("img", { name: "Connection code" })).toBe(old);
    expect(screen.queryByRole("status")).not.toBeInTheDocument();

    await act(async () => resolve({ ...invite(4), expiresInMs: 120_000 }));
    // Drawn again, so it plays its reveal.
    expect(screen.getByRole("img", { name: "Connection code" })).not.toBe(old);
    expect(onClose).not.toHaveBeenCalled();

    // The new window is the one the dialog closes.
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(tauri.closePairingWindow).toHaveBeenCalledWith(4);
  });

  it("offers to allow devices when they can't connect, then shows the code", async () => {
    tauri.openPairingWindow.mockRejectedValueOnce({ kind: "notRunning" });
    tauri.setLibraryHostEnabled.mockResolvedValue({
      enabled: true,
      running: true,
      port: 47474,
      addresses: [],
      error: null,
    });
    render(
      <ConnectDeviceDialog open onClose={vi.fn()} onDevicesChanged={vi.fn()} />,
    );
    expect(
      await screen.findByText(
        "Allow devices to connect on the same network to pair a new one.",
      ),
    ).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Allow devices" }));
    expect(tauri.setLibraryHostEnabled).toHaveBeenCalledWith(true);
    expect(
      await screen.findByRole("img", { name: "Connection code" }),
    ).toBeInTheDocument();
    expect(tauri.openPairingWindow).toHaveBeenCalledTimes(2);
  });

  it("says why devices couldn't be allowed", async () => {
    tauri.openPairingWindow.mockRejectedValueOnce({ kind: "notRunning" });
    tauri.setLibraryHostEnabled.mockResolvedValue({
      enabled: true,
      running: false,
      port: 47474,
      addresses: [],
      error: { kind: "portInUse", port: 47474 },
    });
    render(
      <ConnectDeviceDialog open onClose={vi.fn()} onDevicesChanged={vi.fn()} />,
    );
    fireEvent.click(
      await screen.findByRole("button", { name: "Allow devices" }),
    );
    expect(await screen.findByRole("alert")).toHaveTextContent(
      /Port 47474 is in use/,
    );
    expect(tauri.openPairingWindow).toHaveBeenCalledTimes(1);
  });

  it("says why it couldn't make a new code", async () => {
    await renderDialog();
    tauri.openPairingWindow.mockRejectedValue({ kind: "noAddresses" });
    closeWindow("expired");
    expect(await screen.findByRole("alert")).toBeInTheDocument();
    expect(
      screen.queryByRole("img", { name: "Connection code" }),
    ).not.toBeInTheDocument();
  });

  it("closes its window when the dialog closes", async () => {
    const { onClose, rerender, onDevicesChanged } = await renderDialog();
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(onClose).toHaveBeenCalled();
    expect(tauri.closePairingWindow).toHaveBeenCalledWith(3);

    rerender(
      <ConnectDeviceDialog
        open={false}
        onClose={onClose}
        onDevicesChanged={onDevicesChanged}
      />,
    );
    // Closed once: the unmount finds nothing left to close.
    expect(tauri.closePairingWindow).toHaveBeenCalledTimes(1);
  });

  it("closes its window when it goes away without the button", async () => {
    const { unmount } = await renderDialog();
    unmount();
    expect(tauri.closePairingWindow).toHaveBeenCalledWith(3);
  });

  it("starts fresh when it opens again", async () => {
    const { rerender } = await renderDialog();
    closeWindow("notConfirmed");
    await screen.findByRole("img", { name: "Connection code" });
    expect(
      screen.getByText(/^The device wasn't approved in time/),
    ).toBeInTheDocument();

    const dialog = (open: boolean) => (
      <ConnectDeviceDialog
        open={open}
        onClose={vi.fn()}
        onDevicesChanged={vi.fn()}
      />
    );
    rerender(dialog(false));
    rerender(dialog(true));
    await screen.findByRole("img", { name: "Connection code" });
    expect(
      screen.queryByText(/^The device wasn't approved in time/),
    ).not.toBeInTheDocument();
    expect(steps().map((s) => s.dataset.state)).toEqual(["active", "waiting"]);
  });

  it("reopens at step 1, whatever step it closed at", async () => {
    const { rerender } = await renderDialog();
    emitRequest({
      kind: "ask",
      code: "4719",
      id: 30,
      name: "Phone",
      expiresInMs: 60_000,
    });
    fireEvent.click(screen.getByRole("button", { name: "Approve" }));
    expect(screen.getByRole("status")).toHaveTextContent("Finishing…");

    let resolve: (value: PairingInvite) => void = () => {};
    tauri.openPairingWindow.mockReturnValue(
      new Promise<PairingInvite>((r) => (resolve = r)),
    );
    const dialog = (open: boolean) => (
      <ConnectDeviceDialog
        open={open}
        onClose={vi.fn()}
        onDevicesChanged={vi.fn()}
      />
    );
    rerender(dialog(false));
    rerender(dialog(true));
    // The first frame, before the new code: step 1, as on a first open.
    expect(steps().map((s) => s.dataset.state)).toEqual(["active", "waiting"]);
    expect(document.querySelector(".host-qr--waiting")).toBeTruthy();
    expect(
      screen.queryByRole("img", { name: /^Code on your device/ }),
    ).not.toBeInTheDocument();
    expect(screen.queryByText("Finishing…")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Approve" })).toBeDisabled();

    await act(async () => resolve(invite(5)));
    expect(
      await screen.findByRole("img", { name: "Connection code" }),
    ).toBeInTheDocument();
  });

  it("closes a window that opens after the dialog closed", async () => {
    let resolve: (value: PairingInvite) => void = () => {};
    tauri.openPairingWindow.mockReturnValue(
      new Promise<PairingInvite>((r) => (resolve = r)),
    );
    const { unmount } = render(
      <ConnectDeviceDialog open onClose={vi.fn()} onDevicesChanged={vi.fn()} />,
    );
    unmount();
    await act(async () => resolve(invite(9)));
    await waitFor(() =>
      expect(tauri.closePairingWindow).toHaveBeenCalledWith(9),
    );
  });

  it.each<[Stays, string]>([
    ["failed", "Spiral couldn't save the device. Try again."],
    [
      "closed",
      "The code stopped working because devices can no longer connect.",
    ],
  ])("says why the window closed: %s", async (reason, message) => {
    const { onDevicesChanged, onClose } = await renderDialog();
    closeWindow(reason);
    expect(screen.getByRole("status")).toHaveTextContent(message);
    expect(
      screen.queryByRole("img", { name: "Connection code" }),
    ).not.toBeInTheDocument();
    expect(onDevicesChanged).toHaveBeenCalled();
    expect(onClose).not.toHaveBeenCalled();
    expect(toast.showDevicePairedToast).not.toHaveBeenCalled();
    // Only Close is left: no new code from here.
    expect(screen.getAllByRole("button").map((b) => b.textContent)).toEqual([
      "Close",
    ]);
  });

  it.each<[Stays, string]>([
    ["failed", "error"],
    ["closed", "error"],
  ])("gives the %s result its tone", async (reason, tone) => {
    await renderDialog();
    closeWindow(reason);
    expect(screen.getByRole("status")).toHaveAttribute("data-tone", tone);
  });

  it("keeps the code step's height for the prompt and the result", async () => {
    const offsetHeight = vi
      .spyOn(HTMLElement.prototype, "offsetHeight", "get")
      .mockReturnValue(320);
    try {
      await renderDialog();
      const stage = () =>
        document.querySelector<HTMLElement>(".connect-device__stage");
      expect(stage()?.style.minHeight).toBe("320px");
      emitRequest({
        kind: "ask",
        code: "4719",
        id: 20,
        name: "Phone",
        expiresInMs: 60_000,
      });
      expect(stage()?.style.minHeight).toBe("320px");
      closeWindow("failed");
      expect(stage()?.style.minHeight).toBe("320px");
      expect(stage()).toHaveClass("connect-device--centered");
    } finally {
      offsetHeight.mockRestore();
    }
  });

  it("ignores another generation's events", async () => {
    await renderDialog();
    closeWindow("expired", 2);
    emitWindow({
      generation: 3,
      state: "confirming",
      reason: null,
      deviceId: null,
    });
    expect(
      screen.getByRole("img", { name: "Connection code" }),
    ).toBeInTheDocument();
  });

  it("shows why the window couldn't open", async () => {
    tauri.openPairingWindow.mockRejectedValue({ kind: "noAddresses" });
    render(
      <ConnectDeviceDialog open onClose={vi.fn()} onDevicesChanged={vi.fn()} />,
    );
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent(
      "This computer has no network connection a device could reach.",
    );
    expect(alert).toHaveAttribute("data-tone", "error");
  });

  describe("a paired device that scans the code", () => {
    it("reconnects: closes and names the device in a toast", async () => {
      const { onClose, onDevicesChanged } = await renderDialog();
      closeWindow("reconnected", 3, "dev-1");
      expect(onClose).toHaveBeenCalledTimes(1);
      expect(onDevicesChanged).toHaveBeenCalled();
      await waitFor(() =>
        expect(toast.showDeviceReconnectedToast).toHaveBeenCalledWith(
          "Bryan's iPhone",
        ),
      );
      expect(toast.showDevicePairedToast).not.toHaveBeenCalled();
    });

    it("still says so when the device can't be named", async () => {
      tauri.listPairedDevices.mockRejectedValue(new Error("gone"));
      const { onClose } = await renderDialog();
      closeWindow("reconnected", 3, "dev-1");
      expect(onClose).toHaveBeenCalledTimes(1);
      await waitFor(() =>
        expect(toast.showDeviceReconnectedToast).toHaveBeenCalledWith(null),
      );
    });

    it("ignores another window's reconnect", async () => {
      const { onClose } = await renderDialog();
      closeWindow("reconnected", 2, "dev-1");
      expect(onClose).not.toHaveBeenCalled();
      expect(toast.showDeviceReconnectedToast).not.toHaveBeenCalled();
    });
  });

  describe("the prompt", () => {
    it("approves, then closes and says so in a toast", async () => {
      tauri.listPairedDevices.mockResolvedValue([]);
      const { onDevicesChanged, onClose } = await renderDialog();
      emitRequest({
        kind: "ask",
        code: "4719",
        id: 11,
        name: "Kitchen iPad",
        expiresInMs: 60_000,
      });
      expect(screen.getByRole("alert")).toHaveTextContent(
        "Pair “Kitchen iPad”?",
      );
      // Step 1 is done; its code stays up beside it.
      expect(
        screen.getByRole("img", { name: "Connection code" }),
      ).toBeInTheDocument();
      expect(steps().map((s) => s.dataset.state)).toEqual(["done", "active"]);

      fireEvent.click(screen.getByRole("button", { name: "Approve" }));
      expect(tauri.answerPairingRequest).toHaveBeenCalledWith(11, true);
      expect(screen.queryByRole("alert")).not.toBeInTheDocument();
      // The check code stays up while the host finishes.
      expect(screen.getByRole("status")).toHaveTextContent("Finishing…");
      expect(
        screen.getByRole("img", { name: "Code on your device: 4 7 1 9" }),
      ).toBeInTheDocument();

      // The host numbered it: another device already had the name.
      tauri.listPairedDevices.mockResolvedValue([
        { ...phone, name: "Kitchen iPad", pairedAtMs: 1 },
        { ...phone, id: "dev-2", name: "Kitchen iPad (2)", pairedAtMs: 2 },
      ]);
      closeWindow("paired");
      expect(onClose).toHaveBeenCalledTimes(1);
      expect(onDevicesChanged).toHaveBeenCalled();
      await waitFor(() =>
        expect(toast.showDevicePairedToast).toHaveBeenCalledWith(
          "Kitchen iPad (2)",
        ),
      );
      // Its page opens, to set up downloads.
      expect(useNavigationStore.getState().deviceId).toBe("dev-2");
    });

    it("names the device as asked when the list can't be read", async () => {
      await renderDialog();
      emitRequest({
        kind: "ask",
        code: "4719",
        id: 19,
        name: "Phone",
        expiresInMs: 60_000,
      });
      fireEvent.click(screen.getByRole("button", { name: "Approve" }));
      tauri.listPairedDevices.mockRejectedValue(new Error("gone"));
      closeWindow("paired");
      await waitFor(() =>
        expect(toast.showDevicePairedToast).toHaveBeenCalledWith("Phone"),
      );
      expect(useNavigationStore.getState().deviceId).toBeNull();
    });

    it("waits for a device: empty code boxes and Approve off", async () => {
      await renderDialog();
      expect(steps().map((s) => s.dataset.state)).toEqual([
        "active",
        "waiting",
      ]);
      expect(
        [...document.querySelectorAll(".connect-device__check-digit")].map(
          (d) => d.textContent,
        ),
      ).toEqual(["", "", "", ""]);
      expect(
        screen.queryByRole("img", { name: /^Code on your device/ }),
      ).not.toBeInTheDocument();
      expect(screen.getByRole("button", { name: "Approve" })).toBeDisabled();
    });

    it("shows the check code to compare with the device", async () => {
      await renderDialog();
      emitRequest({
        kind: "ask",
        code: "0472",
        id: 21,
        name: "Phone",
        expiresInMs: 60_000,
      });
      const code = screen.getByRole("img", {
        name: "Code on your device: 0 4 7 2",
      });
      expect(
        [...code.querySelectorAll(".connect-device__check-digit")].map(
          (d) => d.textContent,
        ),
      ).toEqual(["0", "4", "7", "2"]);
    });

    it("counts down the time left to answer", async () => {
      vi.useFakeTimers({ shouldAdvanceTime: true });
      await renderDialog();
      emitRequest({
        kind: "ask",
        code: "4719",
        id: 18,
        name: "Phone",
        expiresInMs: 60_000,
      });
      expect(screen.getByText("Answer within 1:00")).not.toHaveClass(
        "connect-device__countdown--low",
      );
      act(() => {
        vi.advanceTimersByTime(52_000);
      });
      expect(screen.getByText(/^Answer within 0:0\d$/)).toHaveClass(
        "connect-device__countdown--low",
      );
    });

    it("puts Approve first, even for a name a paired device has", async () => {
      // The check code tells the devices apart, not the name.
      await renderDialog();
      emitRequest({
        kind: "ask",
        code: "4719",
        id: 19,
        name: phone.name,
        expiresInMs: 60_000,
      });
      await act(async () => {});
      expect(screen.getByRole("button", { name: "Approve" })).toHaveClass(
        "btn--primary",
      );
      expect(screen.getByRole("button", { name: "Decline" })).toHaveClass(
        "btn--secondary",
      );
    });

    it("declines", async () => {
      await renderDialog();
      emitRequest({
        kind: "ask",
        code: "4719",
        id: 12,
        name: "Phone",
        expiresInMs: 60_000,
      });
      fireEvent.click(screen.getByRole("button", { name: "Decline" }));
      expect(tauri.answerPairingRequest).toHaveBeenCalledWith(12, false);
      closeWindow("declined");
      // Back to step 1 for the next device.
      expect(tauri.openPairingWindow).toHaveBeenCalledTimes(2);
      expect(document.querySelector(".host-qr--waiting")).toBeTruthy();
      expect(
        screen.getByText(/^You declined the device\. Scan the new code/),
      ).toBeInTheDocument();
    });

    it("isolates the name and lets it wrap, as plain text", async () => {
      await renderDialog();
      const name = "‮enohp <b>x</b>" + "Ｗ".repeat(50);
      emitRequest({
        kind: "ask",
        code: "4719",
        id: 13,
        name,
        expiresInMs: 60_000,
      });
      const shown = screen.getByTestId("device-name");
      expect(shown.tagName).toBe("BDI");
      expect(shown).toHaveClass("device-name");
      expect(shown).not.toHaveClass("device-name--truncate");
      expect(shown.textContent).toBe(name);
      expect(shown.querySelector("b")).toBeNull();
      expect(shown).toHaveAttribute("title", name);
    });

    it("asks in step 2's title, the name in quotes", async () => {
      await renderDialog();
      const title = () =>
        steps()[1].querySelector(".connect-device__step-title");
      expect(title()).toHaveTextContent("Approve the connection");
      emitRequest({
        kind: "ask",
        code: "4719",
        id: 22,
        name: "Kitchen iPad",
        expiresInMs: 60_000,
      });
      expect(title()).toHaveTextContent(/^Pair “Kitchen iPad”\?$/);
    });

    it("is dismissed when the device stops waiting", async () => {
      await renderDialog();
      emitRequest({
        kind: "ask",
        code: "4719",
        id: 16,
        name: "Phone",
        expiresInMs: 60_000,
      });
      // Another request's dismissal changes nothing.
      emitRequest({ kind: "dismiss", id: 99 });
      expect(screen.getByRole("alert")).toHaveTextContent("Pair “Phone”?");
      emitRequest({ kind: "dismiss", id: 16 });
      expect(screen.queryByRole("alert")).not.toBeInTheDocument();
      expect(tauri.answerPairingRequest).not.toHaveBeenCalled();
    });

    it.each<["notConfirmed" | "deviceLeft" | "declined" | "contested", RegExp]>(
      [
        ["notConfirmed", /^The device wasn't approved in time/],
        ["deviceLeft", /^The device stopped waiting/],
        ["declined", /^You declined the device/],
        ["contested", /^Another device used this code/],
      ],
    )("goes back to step 1 with a new code when %s", async (reason, notice) => {
      const { onClose } = await renderDialog();
      emitRequest({
        kind: "ask",
        code: "4719",
        id: 23,
        name: "Phone",
        expiresInMs: 60_000,
      });
      let resolve: (value: PairingInvite) => void = () => {};
      tauri.openPairingWindow.mockReturnValue(
        new Promise<PairingInvite>((r) => (resolve = r)),
      );
      emitRequest({ kind: "dismiss", id: 23 });
      closeWindow(reason);

      // The spent code goes: the empty card waits for the new one.
      expect(tauri.openPairingWindow).toHaveBeenCalledTimes(2);
      expect(document.querySelector(".host-qr--waiting")).toBeTruthy();
      expect(steps().map((s) => s.dataset.state)).toEqual([
        "active",
        "waiting",
      ]);
      expect(screen.getByText(notice)).toBeInTheDocument();
      expect(onClose).not.toHaveBeenCalled();

      await act(async () => resolve(invite(4)));
      expect(
        screen.getByRole("img", { name: "Connection code" }),
      ).toBeInTheDocument();
      expect(screen.getByText(notice)).toBeInTheDocument();

      // The next device to ask clears it.
      emitRequest({
        kind: "ask",
        code: "1234",
        id: 24,
        name: "Phone",
        expiresInMs: 60_000,
      });
      expect(screen.queryByText(notice)).not.toBeInTheDocument();
    });

    it("keeps Decline in place, so a double-click can't cancel", async () => {
      const { onClose } = await renderDialog();
      const footer = () => document.querySelector(".modal-footer")!;
      const decline = screen.getByRole("button", { name: "Decline" });
      // Waiting for a device: Cancel on the left, Decline and Approve off.
      expect(decline).toBeDisabled();
      const cancel = screen.getByRole("button", { name: "Cancel" });
      expect(cancel.closest(".modal-footer__start")).toBeTruthy();
      expect(cancel).toHaveClass("btn--ghost");
      expect(
        [...footer().querySelectorAll(".modal-footer__end button")].map(
          (b) => b.textContent,
        ),
      ).toEqual(["Decline", "Approve"]);

      emitRequest({
        kind: "ask",
        code: "4719",
        id: 42,
        name: "Phone",
        expiresInMs: 60_000,
      });
      expect(decline).toBeEnabled();
      fireEvent.click(decline);
      fireEvent.click(decline);
      expect(tauri.answerPairingRequest).toHaveBeenCalledTimes(1);
      expect(tauri.answerPairingRequest).toHaveBeenCalledWith(42, false);
      // The same button, off again; focus moved to Cancel.
      expect(screen.getByRole("button", { name: "Decline" })).toBe(decline);
      expect(decline).toBeDisabled();
      expect(cancel).toHaveFocus();
      expect(onClose).not.toHaveBeenCalled();
    });

    it("moves focus to Cancel after Approve", async () => {
      await renderDialog();
      emitRequest({
        kind: "ask",
        code: "4719",
        id: 43,
        name: "Phone",
        expiresInMs: 60_000,
      });
      fireEvent.click(screen.getByRole("button", { name: "Approve" }));
      expect(screen.getByRole("button", { name: "Cancel" })).toHaveFocus();
    });

    it("drops an earlier attempt's note when the new code expires", async () => {
      await renderDialog();
      emitRequest({
        kind: "ask",
        code: "4719",
        id: 44,
        name: "Phone",
        expiresInMs: 60_000,
      });
      fireEvent.click(screen.getByRole("button", { name: "Decline" }));
      tauri.openPairingWindow.mockResolvedValue(invite(4));
      closeWindow("declined");
      await waitFor(() =>
        expect(
          screen.getByText(/^You declined the device/),
        ).toBeInTheDocument(),
      );
      await screen.findByRole("img", { name: "Connection code" });
      tauri.openPairingWindow.mockResolvedValue(invite(5));
      closeWindow("expired", 4);
      expect(
        screen.queryByText(/^You declined the device/),
      ).not.toBeInTheDocument();
    });

    it("declines a waiting device when the dialog goes away", async () => {
      const { unmount } = await renderDialog();
      emitRequest({
        kind: "ask",
        code: "4719",
        id: 17,
        name: "Phone",
        expiresInMs: 60_000,
      });
      unmount();
      expect(tauri.answerPairingRequest).toHaveBeenCalledWith(17, false);
      expect(tauri.closePairingWindow).toHaveBeenCalledWith(3);
    });
  });

  it("never shows the secret", async () => {
    await renderDialog();
    expect(document.body.textContent).not.toContain(SECRET);
    expect(document.body.innerHTML).not.toContain(SECRET);
  });
});
