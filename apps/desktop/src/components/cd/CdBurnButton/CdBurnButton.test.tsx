import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { CdBurnCancelDialog } from "@/components/cd/CdBurnCancelDialog/CdBurnCancelDialog";
import { CdBurnQuitDialog } from "@/components/cd/CdBurnQuitDialog/CdBurnQuitDialog";
import { burnError, burnState } from "@/lib/cd/cdBurnTestState";
import { useCdBurnStore } from "@/store/useCdBurnStore";
import { useNavigationStore } from "@/store/useNavigationStore";
import { useUpdaterStore } from "@/store/useUpdaterStore";
import type { CdBurnerCheck, CdBurnState } from "@/types/cdBurn";
import { CdBurnButton } from "./CdBurnButton";

const check: CdBurnerCheck = {
  mode: "gaplessWithCdText",
  downgrade: null,
  canTestBurn: true,
  writeSpeeds: [4234, 1764],
  capacitySectors: 359_843,
  manufacturer: null,
};
const start = vi.fn(async () => {});
const tauri = vi.hoisted(() => ({
  cancelCdBurn: vi.fn(async () => {}),
  quitCdBurn: vi.fn(async () => {}),
  continueCdBurn: vi.fn(async () => {}),
}));
vi.mock("@/lib/tauri", async (original) => ({
  ...(await original<object>()),
  ...tauri,
}));

/** The button on the page of the drive that burns, with the dialogs it opens. */
function burning(change: Partial<CdBurnState> = {}) {
  useCdBurnStore.setState({ burn: burnState(change) });
  return render(
    <>
      <CdBurnButton driveId="disk6" check={check} canBurn />
      <CdBurnCancelDialog />
      <CdBurnQuitDialog />
    </>,
  );
}

beforeEach(() => {
  vi.clearAllMocks();
  useCdBurnStore.setState({ ...useCdBurnStore.getInitialState(), start });
  useUpdaterStore.setState(useUpdaterStore.getInitialState());
});

const openMenu = () =>
  fireEvent.click(screen.getByRole("button", { name: "Burn options" }));

describe("CdBurnButton", () => {
  it("asks for the disc's title first, then burns on this drive", () => {
    render(<CdBurnButton driveId="disk6" check={check} canBurn />);
    fireEvent.click(screen.getByRole("button", { name: "Burn" }));
    expect(start).not.toHaveBeenCalled();
    const dialog = screen.getByRole("dialog", { name: "Burn CD" });
    fireEvent.click(within(dialog).getByRole("button", { name: "Burn" }));
    expect(start).toHaveBeenCalledWith("disk6", {
      testBurn: true,
      speeds: [4234, 1764],
    });
  });

  it("waits for the drive's answer and a list that fits", () => {
    const { rerender } = render(
      <CdBurnButton driveId="disk6" check={null} canBurn />,
    );
    expect(screen.getByRole("button", { name: "Burn" })).toBeDisabled();
    rerender(<CdBurnButton driveId="disk6" check={check} canBurn={false} />);
    expect(screen.getByRole("button", { name: "Burn" })).toBeDisabled();
  });

  it("waits for an update to be installed, whatever a check finds", () => {
    render(<CdBurnButton driveId="disk6" check={check} canBurn />);
    fireEvent.click(screen.getByRole("button", { name: "Burn" }));
    act(() =>
      useUpdaterStore.setState({ installing: true, status: "available" }),
    );
    // The one on the page, and the one in the open dialog.
    for (const button of screen.getAllByRole("button", {
      name: "Burn",
      hidden: true,
    })) {
      expect(button).toBeDisabled();
    }
    act(() => useUpdaterStore.setState({ installing: false, status: "error" }));
    const dialog = screen.getByRole("dialog", { name: "Burn CD" });
    expect(within(dialog).getByRole("button", { name: "Burn" })).toBeEnabled();
  });

  it("offers the drive's speeds, a test burn and an audio check", () => {
    render(<CdBurnButton driveId="disk6" check={check} canBurn />);
    openMenu();
    expect(
      screen.getByRole("menuitemcheckbox", {
        name: "Verify after burning",
      }),
    ).toHaveAttribute("aria-checked", "false");
    fireEvent.click(
      screen.getByRole("menuitemcheckbox", { name: "Test burn first" }),
    );
    expect(
      screen.getByRole("menuitemradio", { name: "Maximum" }),
    ).toHaveAttribute("aria-checked", "true");
    fireEvent.click(screen.getByRole("menuitemradio", { name: "10x" }));
    expect(useCdBurnStore.getState().options).toEqual({
      testFirst: true,
      verifyAudio: false,
      speed: 1764,
    });
  });

  it("offers no test burn when the drive can't do one", () => {
    render(
      <CdBurnButton
        driveId="disk6"
        check={{ ...check, canTestBurn: false }}
        canBurn
      />,
    );
    openMenu();
    expect(
      screen.queryByRole("menuitemcheckbox", { name: "Test burn first" }),
    ).not.toBeInTheDocument();
  });

  it("leads to the running burn instead of starting another", () => {
    useCdBurnStore.setState({ burn: burnState() });
    render(<CdBurnButton driveId="disk7" check={check} canBurn />);
    fireEvent.click(screen.getByRole("button", { name: "Burning…" }));
    expect(start).not.toHaveBeenCalled();
    expect(useNavigationStore.getState().cdDriveId).toBe("disk6");
  });

  it("is Cancel on the drive that burns", () => {
    burning({ cancelSpoilsDisc: false, phase: { name: "preparingAudio" } });
    expect(screen.queryByRole("button", { name: "Burn" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(tauri.cancelCdBurn).toHaveBeenCalledOnce();
  });

  it("warns before cancelling ruins the disc", () => {
    burning();
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(
      screen.getByText(/partly written.*can't be used anymore/),
    ).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Cancel Burn" }));
    expect(tauri.cancelCdBurn).toHaveBeenCalledOnce();
  });

  it("can't cancel while the disc is being finished", () => {
    burning({ canCancel: false, phase: { name: "finishing" } });
    expect(screen.getByRole("button", { name: "Cancel" })).toBeDisabled();
  });

  it("continues once the disc is back after the test burn", () => {
    burning({
      status: "needsDisc",
      pass: "test",
      discProblem: burnError({ code: "discNotBlank", discSpoiled: false }),
    });
    fireEvent.click(screen.getByRole("button", { name: "Continue" }));
    expect(tauri.continueCdBurn).toHaveBeenCalledOnce();
    expect(screen.getByRole("button", { name: "Cancel" })).toBeEnabled();
  });
});

describe("quitting mid-burn", () => {
  it.each([
    [{}, /the disc can't be used anymore/],
    [
      { cancelSpoilsDisc: false, phase: { name: "preparingAudio" } },
      /the disc stays blank/,
    ],
    [{ canCancel: false }, /quit as soon as the disc is done/],
    [
      { cancelSpoilsDisc: false, phase: { name: "verifying" } },
      /rest of the check is skipped/,
    ],
  ] as [Partial<CdBurnState>, RegExp][])(
    "says what it does to the disc (%#)",
    (change, text) => {
      burning(change);
      act(() => useCdBurnStore.getState().openQuitPrompt());
      expect(screen.getByText(text)).toBeInTheDocument();
    },
  );

  it("waits for the drive after the user agreed", () => {
    burning();
    act(() => useCdBurnStore.getState().openQuitPrompt());
    fireEvent.click(screen.getByRole("button", { name: "Quit" }));
    expect(screen.getByText(/Stopping the burn/)).toBeInTheDocument();
    act(() =>
      useCdBurnStore.setState({ burn: burnState({ cancelling: true }) }),
    );
    expect(screen.getByRole("button", { name: "Quit" })).toBeDisabled();
  });
});
