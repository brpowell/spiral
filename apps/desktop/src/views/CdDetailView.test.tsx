import { act, fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { burnState } from "@/lib/cd/cdBurnTestState";
import { useCdBurningAvailable } from "@/store/useCdBurningAvailableStore";
import { useCdBurnStore } from "@/store/useCdBurnStore";
import { useCdStore } from "@/store/useCdStore";
import { useNavigationStore } from "@/store/useNavigationStore";
import type { CdDisc, CdDiscState } from "@/types/cd";
import type { CdBurnState } from "@/types/cdBurn";
import { CdDetailView } from "./CdDetailView";

vi.mock("@/lib/tauri", async (original) => ({
  ...(await original<object>()),
  setCdDetailDrive: vi.fn(async () => {}),
  checkCdBurner: vi.fn(() => new Promise(() => {})),
}));
vi.mock("@/lib/cd/cdArt", async (original) => ({
  ...(await original<object>()),
  ensureCdHeroArtValid: vi.fn(async () => true),
}));
vi.mock("@/store/useCdBurningAvailableStore", async (original) => ({
  ...(await original<object>()),
  useCdBurningAvailable: vi.fn(() => true),
}));
vi.mock("@/components/cd/CdBurnTrackList/CdBurnTrackList", () => ({
  CdBurnTrackList: ({ burn }: { burn?: { status: string } | null }) => (
    <div data-testid="burn-list" data-burn={burn?.status} />
  ),
}));

const ejectDrive = vi.fn(async () => {});

function show(state: CdDiscState) {
  const disc: CdDisc = { driveId: "disk6", state, tracks: [] };
  useCdStore.setState({
    drives: [{ id: "disk6", name: "Burner", hasDisc: true }],
    discsByDriveId: { disk6: disc },
    loadDisc: vi.fn(async () => disc),
    ejectDrive,
  });
  return render(<CdDetailView driveId="disk6" albums={[]} artists={[]} />);
}

beforeEach(() => {
  vi.clearAllMocks();
  vi.mocked(useCdBurningAvailable).mockReturnValue(true);
  useCdBurnStore.setState(useCdBurnStore.getInitialState());
});

const alert = () => screen.queryByText(/isn't a usable audio CD/);

describe("CdDetailView", () => {
  it.each([
    ["written", true],
    ["notWritable", true],
    ["written", false],
  ] as const)(
    "offers only to eject a %s disc (burning on: %s)",
    (state, burning) => {
      vi.mocked(useCdBurningAvailable).mockReturnValue(burning);
      show(state);
      expect(alert()).toBeInTheDocument();
      expect(screen.queryByTestId("burn-list")).toBeNull();
      expect(screen.getAllByRole("button")).toHaveLength(1);
      fireEvent.click(screen.getByRole("button", { name: "Eject" }));
      expect(ejectDrive).toHaveBeenCalledWith("disk6");
    },
  );

  it("shows the burn list for a blank disc", () => {
    show("blank");
    expect(alert()).toBeNull();
    expect(screen.getByTestId("burn-list")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Eject" })).toBeNull();
  });

  it("keeps the burn on the page when its disc already reads as written", () => {
    useCdBurnStore.setState({ burn: burnState() });
    show("written");
    expect(alert()).toBeNull();
    expect(screen.getByTestId("burn-list")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Cancel" })).toBeInTheDocument();
  });

  it("stays as it was while the test burn's disc is out", () => {
    show("blank");
    const title = screen.getByRole("heading", { level: 1 }).textContent;
    act(() => useCdBurnStore.getState().receive(burnState({ pass: "test" })));
    act(() => {
      const waiting = burnState({ pass: "test", status: "needsDisc" });
      useCdBurnStore.getState().receive(waiting);
      useCdStore.setState({ drives: [], discsByDriveId: {} });
    });
    expect(screen.getByRole("heading", { level: 1 })).toHaveTextContent(title!);
    expect(screen.getByTestId("burn-list").dataset.burn).toBe("needsDisc");
    expect(
      screen.getByRole("button", { name: "Continue" }),
    ).toBeInTheDocument();
  });

  describe("when a burn finishes", () => {
    function finish(change: Partial<CdBurnState> = {}) {
      useNavigationStore.setState({ cdDriveId: "disk6" });
      const page = show("blank");
      act(() => useCdBurnStore.getState().receive(burnState()));
      act(() => {
        const finished = burnState({ status: "finished", ...change });
        useCdBurnStore.getState().receive(finished);
      });
      // The disc is read again, and is an audio CD now.
      act(() =>
        useCdStore.setState({
          discsByDriveId: {
            disk6: {
              driveId: "disk6",
              state: "audio",
              tracks: [{ number: 1, title: "Track 1", durationSeconds: 60 }],
            } as CdDisc,
          },
        }),
      );
      return page;
    }

    it("stays on the burn, done, until the user leaves", () => {
      const page = finish();
      expect(screen.getByText(/ready to play/)).toBeInTheDocument();
      expect(screen.getByTestId("burn-list").dataset.burn).toBe("finished");
      expect(screen.getByRole("button", { name: "Burn" })).toBeDisabled();
      expect(screen.queryByRole("button", { name: "Play all" })).toBeNull();

      page.unmount();
      render(<CdDetailView driveId="disk6" albums={[]} artists={[]} />);
      expect(screen.queryByText(/ready to play/)).toBeNull();
      expect(screen.queryByTestId("burn-list")).toBeNull();
    });

    it("says so when the disc isn't right", () => {
      finish({
        verification: {
          trackList: "passed",
          cdText: "failed",
          audio: "skipped",
        },
      });
      expect(screen.queryByText(/ready to play/)).toBeNull();
      expect(screen.getByText(/but check it.*track names/)).toBeInTheDocument();
    });
  });
});
