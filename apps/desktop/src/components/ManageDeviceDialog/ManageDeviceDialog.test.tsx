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
  autoDownloadNewTracks,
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
  autoDownloadNewTracks: vi.fn(),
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

/** Flips the switch and clicks Save. */
async function switchAndSave() {
  fireEvent.click(await enabledSwitch());
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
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
    vi.mocked(autoDownloadNewTracks).mockResolvedValue(true);
    vi.mocked(listPairedDevices).mockResolvedValue([]);
    vi.mocked(revokePairedDevice).mockReset();
    vi.mocked(revokePairedDevice).mockResolvedValue(true);
  });

  it("cancels without saving the switch", async () => {
    const onClose = renderDialog();
    fireEvent.click(await enabledSwitch());
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(onClose).toHaveBeenCalled();
    expect(editDeviceDownloads).not.toHaveBeenCalled();
  });

  it("asks nothing until Save, which needs a change", async () => {
    renderDialog();
    const toggle = await enabledSwitch();
    const save = screen.getByRole("button", { name: "Save" });
    expect(save).toBeDisabled();
    fireEvent.click(toggle);
    expect(toggle).toBeChecked();
    expect(save).toBeEnabled();
    expect(screen.getAllByRole("dialog")).toHaveLength(1);
    // Back as it was: nothing to save.
    fireEvent.click(toggle);
    expect(save).toBeDisabled();
  });

  it("closes once saved", async () => {
    const onClose = renderDialog();
    await switchAndSave();
    fireEvent.click(
      within(await prompt()).getByRole("button", {
        name: "Download everything",
      }),
    );
    await waitFor(() => expect(onClose).toHaveBeenCalled());
  });

  it("leaves out downloads for a device that can't store any", () => {
    renderDialog({ ...phone, supportsDownloads: false });
    expect(screen.queryByRole("switch")).toBeNull();
    expect(screen.getByRole("button", { name: "Unpair…" })).toBeEnabled();
    expect(screen.queryByRole("button", { name: "Save" })).toBeNull();
    expect(screen.getByRole("button", { name: "Close" })).toBeEnabled();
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
    it("downloads everything, removed tracks too", async () => {
      renderDialog();
      await switchAndSave();
      const dialog = await prompt();
      expect(dialog).toHaveTextContent(
        "Would you like to fully download your library now?",
      );
      expect(dialog).not.toHaveTextContent("removed earlier");
      fireEvent.click(
        within(dialog).getByRole("button", { name: "Download everything" }),
      );
      expect(editDeviceDownloads).toHaveBeenCalledWith("phone", {
        op: "switchOn",
        clearExclusions: true,
      });
      expect(autoDownloadNewTracks).not.toHaveBeenCalled();
    });

    it("leaves the library off the device when not now", async () => {
      const onClose = renderDialog();
      await switchAndSave();
      const dialog = await prompt();
      expect(
        within(dialog)
          .getAllByRole("button")
          .map((button) => button.textContent),
      ).toEqual(["Not now", "Download everything"]);
      fireEvent.click(within(dialog).getByRole("button", { name: "Not now" }));
      expect(autoDownloadNewTracks).toHaveBeenCalledWith("phone");
      expect(editDeviceDownloads).not.toHaveBeenCalled();
      await waitFor(() => expect(onClose).toHaveBeenCalled());
    });

    it("shows the storage it would take", async () => {
      renderDialog({ ...phone, totalBytes: 128_000_000_000 });
      await switchAndSave();
      const bar = within(await prompt()).getByRole("list", {
        name: "Device storage",
      });
      expect(
        within(bar)
          .getAllByRole("listitem")
          .map((item) => item.textContent),
      ).toEqual([
        expect.stringMatching(/^Spiral 0/),
        "To download 8.1 GB",
        "Other 108 GB",
        "Free after 11.9 GB",
      ]);
    });

    it("leaves the bar out for a device that hasn't said its size", async () => {
      renderDialog();
      await switchAndSave();
      expect(within(await prompt()).queryByRole("list")).toBeNull();
    });

    it("warns when it won't fit", async () => {
      renderDialog({ ...phone, freeBytes: 1_000_000_000 });
      await switchAndSave();
      expect(await prompt()).toHaveTextContent(
        "That's more than the space Kitchen iPhone has free.",
      );
    });

    it("asks nothing when everything is already there", async () => {
      switchOn = { ...switchOn, tracksWithExcluded: 0, bytesWithExcluded: 0 };
      renderDialog();
      await switchAndSave();
      expect(editDeviceDownloads).toHaveBeenCalledWith("phone", {
        op: "switchOn",
        clearExclusions: true,
      });
      expect(screen.getAllByRole("dialog")).toHaveLength(1);
    });

    it("goes back to the dialog when cancelled", async () => {
      const onClose = renderDialog();
      await switchAndSave();
      await prompt();
      fireEvent.keyDown(window, { key: "Escape" });
      expect(editDeviceDownloads).not.toHaveBeenCalled();
      // Still open, with the change unsaved.
      expect(onClose).not.toHaveBeenCalled();
      expect(screen.getByRole("switch")).toBeChecked();
    });
  });

  describe("switching off", () => {
    beforeEach(() => {
      auto = true;
    });

    it("keeps downloaded files by default", async () => {
      renderDialog();
      const toggle = await enabledSwitch();
      expect(toggle).toBeChecked();
      await switchAndSave();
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
      const toggle = await enabledSwitch();
      expect(toggle).toBeChecked();
      await switchAndSave();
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
    await switchAndSave();
    const dialog = await prompt();
    fireEvent.click(
      within(dialog).getByRole("button", { name: "Download everything" }),
    );
    expect(await screen.findByRole("alert")).toHaveTextContent("disk full");
  });
});
