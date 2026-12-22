import { fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { burnState } from "@/lib/cd/cdBurnTestState";
import { useCdBurningAvailable } from "@/store/useCdBurningAvailableStore";
import { useCdBurnStore } from "@/store/useCdBurnStore";
import { useCdStore } from "@/store/useCdStore";
import type { CdDisc, CdDiscState } from "@/types/cd";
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
  CdBurnTrackList: () => <div data-testid="burn-list" />,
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

const alert = () => screen.queryByText(/couldn't be detected as an audio CD/);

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
});
