import {
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { useDeviceDownloads } from "@/hooks/useDeviceDownloads";
import {
  editDeviceDownloads,
  getDeviceDownloads,
  listPairedDevices,
  revokePairedDevice,
} from "@/lib/tauri";
import type { PairedDevice, SwitchOnPreview } from "@/types/libraryHost";
import { ManageDeviceDialog } from "./ManageDeviceDialog";

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn().mockResolvedValue(() => {}),
}));

vi.mock("@/lib/tauri", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/tauri")>()),
  getDeviceDownloads: vi.fn(),
  editDeviceDownloads: vi.fn(),
  listPairedDevices: vi.fn(),
  revokePairedDevice: vi.fn(),
}));

const phone: PairedDevice = {
  id: "phone",
  name: "Kitchen iPhone",
  pairedAtMs: 0,
  lastSeenAtMs: 0,
  lastSyncedAtMs: null,
  lastSyncedRev: null,
  supportsDownloads: true,
  freeBytes: 20_000_000_000,
  totalBytes: null,
};

/** What the fake host holds. */
let auto: boolean;
let switchOn: SwitchOnPreview;

function renderDialog(device: PairedDevice = phone) {
  const onClose = vi.fn();
  function Dialog() {
    const downloads = useDeviceDownloads(
      device.supportsDownloads ? device.id : null,
    );
    return (
      <ManageDeviceDialog
        open
        onClose={onClose}
        device={device}
        downloads={downloads}
      />
    );
  }
  render(<Dialog />);
  return onClose;
}

/** The switch, once the downloads have loaded. */
async function enabledSwitch() {
  const toggle = await screen.findByRole("switch");
  await waitFor(() => expect(toggle).toBeEnabled());
  return toggle;
}

/** The question over the Manage dialog. */
async function prompt(): Promise<HTMLElement> {
  await waitFor(() => expect(screen.getAllByRole("dialog")).toHaveLength(2));
  return screen
    .getAllByRole("dialog")
    .find((dialog) => dialog.classList.contains("alert-confirmation"))!;
}

describe("ManageDeviceDialog", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    auto = false;
    switchOn = {
      excluded: 37,
      tracks: 120,
      bytes: 6_200_000_000,
      tracksWithExcluded: 157,
      bytesWithExcluded: 8_100_000_000,
    };
    vi.mocked(getDeviceDownloads).mockImplementation(async () => ({
      auto,
      counts: {
        downloaded: 0,
        queued: 0,
        removing: 0,
        outOfDate: 0,
        notDownloaded: 0,
      },
      total: 0,
      pages: [],
      switchOn,
    }));
    vi.mocked(editDeviceDownloads).mockReset();
    vi.mocked(editDeviceDownloads).mockResolvedValue(true);
    vi.mocked(listPairedDevices).mockResolvedValue([]);
    vi.mocked(revokePairedDevice).mockReset();
    vi.mocked(revokePairedDevice).mockResolvedValue(true);
  });

  it("closes", () => {
    const onClose = renderDialog();
    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    expect(onClose).toHaveBeenCalled();
  });

  it("leaves out downloads for a device that can't store any", () => {
    renderDialog({ ...phone, supportsDownloads: false });
    expect(screen.queryByRole("switch")).toBeNull();
    expect(screen.getByRole("button", { name: "Unpair…" })).toBeEnabled();
  });

  describe("unpairing", () => {
    it("asks first, then unpairs and reloads the list", async () => {
      renderDialog();
      fireEvent.click(screen.getByRole("button", { name: "Unpair…" }));
      const dialog = await prompt();
      expect(dialog).toHaveTextContent(
        "Kitchen iPhone will no longer be able to connect.",
      );
      expect(revokePairedDevice).not.toHaveBeenCalled();
      fireEvent.click(within(dialog).getByRole("button", { name: "Unpair" }));
      expect(revokePairedDevice).toHaveBeenCalledWith("phone");
      await waitFor(() => expect(listPairedDevices).toHaveBeenCalled());
    });

    it("does nothing when cancelled", async () => {
      renderDialog();
      fireEvent.click(screen.getByRole("button", { name: "Unpair…" }));
      fireEvent.click(
        within(await prompt()).getByRole("button", { name: "Cancel" }),
      );
      expect(revokePairedDevice).not.toHaveBeenCalled();
    });

    it("says why it failed", async () => {
      vi.mocked(revokePairedDevice).mockRejectedValue({
        kind: "other",
        message: "disk full",
      });
      renderDialog();
      fireEvent.click(screen.getByRole("button", { name: "Unpair…" }));
      fireEvent.click(
        within(await prompt()).getByRole("button", { name: "Unpair" }),
      );
      expect(await screen.findByRole("alert")).toHaveTextContent("disk full");
    });
  });

  describe("switching on", () => {
    it("names the size, free space and the tracks removed earlier", async () => {
      renderDialog();
      fireEvent.click(await enabledSwitch());
      const dialog = await prompt();
      expect(dialog).toHaveTextContent(
        "120 tracks (6.2 GB) will download to Kitchen iPhone. It has 20 GB free.",
      );
      expect(dialog).toHaveTextContent(
        "37 tracks you removed earlier will stay off this device.",
      );
      const include = within(dialog).getByRole("checkbox", {
        name: "Include them too",
      });
      expect(include).not.toBeChecked();
      fireEvent.click(within(dialog).getByRole("button", { name: "Turn on" }));
      expect(editDeviceDownloads).toHaveBeenCalledWith("phone", {
        op: "switchOn",
        clearExclusions: false,
      });
    });

    it("includes the removed tracks when asked", async () => {
      renderDialog();
      fireEvent.click(await enabledSwitch());
      const dialog = await prompt();
      fireEvent.click(
        within(dialog).getByRole("checkbox", { name: "Include them too" }),
      );
      expect(dialog).toHaveTextContent("157 tracks (8.1 GB)");
      fireEvent.click(within(dialog).getByRole("button", { name: "Turn on" }));
      expect(editDeviceDownloads).toHaveBeenCalledWith("phone", {
        op: "switchOn",
        clearExclusions: true,
      });
    });

    it("warns when it won't fit and leaves out the excluded line when none", async () => {
      switchOn = { ...switchOn, excluded: 0 };
      renderDialog({ ...phone, freeBytes: 1_000_000_000 });
      fireEvent.click(await enabledSwitch());
      const dialog = await prompt();
      expect(dialog).toHaveTextContent(
        "That's more than the space Kitchen iPhone has free.",
      );
      expect(within(dialog).queryByRole("checkbox")).toBeNull();
    });

    it("does nothing when cancelled", async () => {
      renderDialog();
      fireEvent.click(await enabledSwitch());
      const dialog = await prompt();
      fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
      expect(editDeviceDownloads).not.toHaveBeenCalled();
      expect(screen.getByRole("switch")).not.toBeChecked();
    });
  });

  describe("switching off", () => {
    beforeEach(() => {
      auto = true;
    });

    it("keeps downloaded files by default", async () => {
      renderDialog();
      const toggle = await screen.findByRole("switch");
      await waitFor(() => expect(toggle).toBeChecked());
      fireEvent.click(toggle);
      const dialog = await prompt();
      expect(dialog).toHaveTextContent(
        "What should happen to the tracks already on Kitchen iPhone?",
      );
      const buttons = within(dialog).getAllByRole("button");
      // The primary, last button is Keep.
      expect(buttons[buttons.length - 1]).toHaveTextContent(
        "Keep downloaded files",
      );
      fireEvent.click(buttons[buttons.length - 1]);
      expect(editDeviceDownloads).toHaveBeenCalledWith("phone", {
        op: "switchOff",
        keep: true,
      });
    });

    it("can remove all", async () => {
      renderDialog();
      const toggle = await screen.findByRole("switch");
      await waitFor(() => expect(toggle).toBeChecked());
      fireEvent.click(toggle);
      const dialog = await prompt();
      fireEvent.click(
        within(dialog).getByRole("button", { name: "Remove all" }),
      );
      expect(editDeviceDownloads).toHaveBeenCalledWith("phone", {
        op: "switchOff",
        keep: false,
      });
    });
  });

  it("shows a failed edit", async () => {
    vi.mocked(editDeviceDownloads).mockRejectedValue({
      kind: "other",
      message: "disk full",
    });
    renderDialog();
    fireEvent.click(await enabledSwitch());
    const dialog = await prompt();
    fireEvent.click(within(dialog).getByRole("button", { name: "Turn on" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("disk full");
  });
});
