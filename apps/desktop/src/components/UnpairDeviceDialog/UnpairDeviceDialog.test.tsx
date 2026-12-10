import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { listPairedDevices, revokePairedDevice } from "@/lib/tauri";
import type { PairedDevice } from "@/types/libraryHost";
import { UnpairDeviceDialog } from "./UnpairDeviceDialog";

vi.mock("@/lib/tauri", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/tauri")>()),
  listPairedDevices: vi.fn(),
  revokePairedDevice: vi.fn(),
}));

const phone = { id: "phone", name: "Kitchen iPhone" } as PairedDevice;

function renderDialog() {
  const onClose = vi.fn();
  render(<UnpairDeviceDialog open onClose={onClose} device={phone} />);
  return onClose;
}

const click = (name: string) =>
  fireEvent.click(screen.getByRole("button", { name }));

describe("UnpairDeviceDialog", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.mocked(listPairedDevices).mockResolvedValue([]);
    vi.mocked(revokePairedDevice).mockReset();
    vi.mocked(revokePairedDevice).mockResolvedValue(true);
  });

  it("asks first, then unpairs and reloads the list", async () => {
    const onClose = renderDialog();
    expect(screen.getByRole("dialog")).toHaveTextContent(
      "Kitchen iPhone will no longer be able to connect.",
    );
    expect(revokePairedDevice).not.toHaveBeenCalled();
    click("Unpair");
    expect(revokePairedDevice).toHaveBeenCalledWith("phone");
    await waitFor(() => expect(onClose).toHaveBeenCalled());
    expect(listPairedDevices).toHaveBeenCalled();
  });

  it("does nothing when cancelled", () => {
    const onClose = renderDialog();
    click("Cancel");
    expect(onClose).toHaveBeenCalled();
    expect(revokePairedDevice).not.toHaveBeenCalled();
  });

  it("stays open and says why it failed", async () => {
    vi.mocked(revokePairedDevice).mockRejectedValue({
      kind: "other",
      message: "disk full",
    });
    const onClose = renderDialog();
    click("Unpair");
    expect(await screen.findByRole("alert")).toHaveTextContent("disk full");
    expect(onClose).not.toHaveBeenCalled();
  });
});
