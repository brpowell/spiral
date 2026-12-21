import { fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { burnState } from "@/lib/cd/cdBurnTestState";
import { useCdBurnStore } from "@/store/useCdBurnStore";
import { useNavigationStore } from "@/store/useNavigationStore";
import type { CdBurnerCheck } from "@/types/cdBurn";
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

beforeEach(() => {
  start.mockClear();
  useCdBurnStore.setState({ ...useCdBurnStore.getInitialState(), start });
});

const openMenu = () =>
  fireEvent.click(screen.getByRole("button", { name: "Burn options" }));

describe("CdBurnButton", () => {
  it("burns on this drive", () => {
    render(<CdBurnButton driveId="disk6" check={check} canBurn />);
    fireEvent.click(screen.getByRole("button", { name: "Burn" }));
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

  it("offers the drive's speeds, a test burn and an audio check", () => {
    render(<CdBurnButton driveId="disk6" check={check} canBurn />);
    openMenu();
    expect(
      screen.getByRole("menuitemcheckbox", {
        name: "Verify Audio After Burning",
      }),
    ).toHaveAttribute("aria-checked", "false");
    fireEvent.click(
      screen.getByRole("menuitemcheckbox", { name: "Test Burn First" }),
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
      screen.queryByRole("menuitemcheckbox", { name: "Test Burn First" }),
    ).not.toBeInTheDocument();
  });

  it("leads to the running burn instead of starting another", () => {
    useCdBurnStore.setState({ burn: burnState() });
    render(<CdBurnButton driveId="disk7" check={check} canBurn />);
    fireEvent.click(screen.getByRole("button", { name: "Burning…" }));
    expect(start).not.toHaveBeenCalled();
    expect(useNavigationStore.getState().cdDriveId).toBe("disk6");
  });
});
