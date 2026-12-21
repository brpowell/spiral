import { act, fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { CdBurnCancelDialog } from "@/components/cd/CdBurnCancelDialog/CdBurnCancelDialog";
import { CdBurnQuitDialog } from "@/components/cd/CdBurnQuitDialog/CdBurnQuitDialog";
import { burnError, burnState } from "@/lib/cd/cdBurnTestState";
import { useCdBurnStore } from "@/store/useCdBurnStore";
import type { CdBurnState } from "@/types/cdBurn";
import { burnHeading, CdBurnStatus } from "./CdBurnStatus";

const tauri = vi.hoisted(() => ({
  cancelCdBurn: vi.fn(async () => {}),
  quitCdBurn: vi.fn(async () => {}),
  continueCdBurn: vi.fn(async () => {}),
  dismissCdBurn: vi.fn(async () => {}),
}));
vi.mock("@/lib/tauri", async (original) => ({
  ...(await original<object>()),
  ...tauri,
}));

const show = (change: Partial<CdBurnState> = {}) =>
  act(() => useCdBurnStore.setState({ burn: burnState(change) }));

const onDone = vi.fn();

/** As the CD page has it: the store's burn. */
function Status() {
  const burn = useCdBurnStore((s) => s.burn);
  return burn ? <CdBurnStatus burn={burn} onDone={onDone} /> : null;
}

function open(change: Partial<CdBurnState> = {}) {
  useCdBurnStore.setState({ burn: burnState(change) });
  return render(
    <>
      <Status />
      <CdBurnCancelDialog />
      <CdBurnQuitDialog />
    </>,
  );
}

beforeEach(() => {
  vi.clearAllMocks();
  useCdBurnStore.setState(useCdBurnStore.getInitialState());
});

describe("CdBurnStatus", () => {
  it("shows the step, progress, time left, speed and buffer", () => {
    open();
    expect(screen.getByRole("status")).toHaveTextContent(
      "Writing track 2 of 3…",
    );
    expect(screen.getByRole("progressbar")).toHaveAttribute(
      "aria-valuenow",
      "50",
    );
    expect(screen.getByText("About 2m left · 24x")).toBeInTheDocument();
    expect(screen.getByText(/Buffer: Healthy/)).toBeInTheDocument();
  });

  it("warns before cancelling ruins the disc", async () => {
    open();
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(
      screen.getByText(/partly written.*can't be used anymore/),
    ).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Cancel Burn" }));
    expect(tauri.cancelCdBurn).toHaveBeenCalledOnce();
  });

  it("can't be cancelled while the disc is being finished", () => {
    open({ canCancel: false, phase: { name: "finishing" } });
    expect(screen.getByRole("button", { name: "Cancel" })).toBeDisabled();
  });

  it("asks for the disc back after the test burn", () => {
    open({
      status: "needsDisc",
      pass: "test",
      discProblem: burnError({
        code: "discNotBlank",
        retry: "newDisc",
        discSpoiled: false,
      }),
    });
    expect(screen.getByText(/still blank. Put it back in/)).toBeInTheDocument();
    expect(screen.getByRole("alert")).toHaveTextContent(
      "This disc isn't blank.",
    );
    fireEvent.click(screen.getByRole("button", { name: "Continue" }));
    expect(tauri.continueCdBurn).toHaveBeenCalledOnce();
  });

  it("says what failed and that the disc is lost", () => {
    open({ status: "failed", error: burnError() });
    expect(screen.getByRole("alert")).toHaveTextContent(
      "Writing failed at 34:12.",
    );
    expect(
      screen.getByText("This disc can't be used anymore."),
    ).toBeInTheDocument();
  });

  it("keeps a disc that differs apart from a failed burn", () => {
    open({
      status: "finished",
      verification: { trackList: "passed", cdText: "passed", audio: "failed" },
    });
    expect(
      screen.getByText("The audio on the disc differs from your files."),
    ).toBeInTheDocument();
  });

  it("is done when the user says so", () => {
    open({ status: "cancelled", error: burnError({ code: "cancelled" }) });
    expect(screen.queryByRole("button", { name: "Cancel" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Done" }));
    expect(onDone).toHaveBeenCalledOnce();
  });
});

describe("the page's title", () => {
  it.each([
    [{}, "Burning Album"],
    [{ pass: "test" }, "Testing Album"],
    [
      {
        status: "finished",
        verification: {
          trackList: "passed",
          cdText: "passed",
          audio: "passed",
        },
      },
      "Album is ready",
    ],
    [
      {
        status: "finished",
        verification: {
          trackList: "passed",
          cdText: "passed",
          audio: "failed",
        },
      },
      "Album is burned, but check it",
    ],
    [{ status: "failed", discTitle: "" }, "Couldn't burn your CD"],
  ] as [Partial<CdBurnState>, string][])(
    "says how it went (%#)",
    (change, title) => {
      expect(burnHeading(burnState(change))).toBe(title);
    },
  );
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
      open(change);
      act(() => useCdBurnStore.getState().openQuitPrompt());
      expect(screen.getByText(text)).toBeInTheDocument();
    },
  );

  it("waits for the drive after the user agreed", async () => {
    open();
    act(() => useCdBurnStore.getState().openQuitPrompt());
    fireEvent.click(screen.getByRole("button", { name: "Quit" }));
    expect(screen.getByText(/Stopping the burn/)).toBeInTheDocument();
    show({ cancelling: true });
    expect(screen.getByRole("button", { name: "Quit" })).toBeDisabled();
  });
});
