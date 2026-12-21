import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { AppMenuHandlers } from "@/lib/windows/appMenu";
import { devCdBurner, useDevCdBurnerStore } from "@/lib/cd/devCdBurner";
import { useOnboardingStore } from "@/store/useOnboardingStore";
import { WindowTitleBar } from "./WindowTitleBar";

vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({
    isMaximized: () => Promise.resolve(false),
    onResized: () => Promise.resolve(() => {}),
    minimize: () => Promise.resolve(),
    toggleMaximize: () => Promise.resolve(),
    close: () => Promise.resolve(),
  }),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: () => Promise.resolve(() => {}),
}));

vi.mock("@/lib/windows/appMenu", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/lib/windows/appMenu")>();
  return {
    ...actual,
    linkedPacksAvailable: vi.fn().mockResolvedValue(false),
  };
});

const handlers: AppMenuHandlers = {
  addToLibrary: vi.fn(),
  refreshLibraryMetadata: vi.fn(),
  fetchMissingLyrics: vi.fn(),
  newPlaylist: vi.fn(),
  openPreferences: vi.fn(),
  checkForUpdates: vi.fn(),
  openAbout: vi.fn(),
  openSkinMode: vi.fn(),
  openAppearance: vi.fn(),
  openEqualizer: vi.fn(),
  openActivityLogs: vi.fn(),
  reloadLinkedPacks: vi.fn(),
  quit: vi.fn(),
};

describe("WindowTitleBar", () => {
  afterEach(() => {
    useOnboardingStore.setState({ open: false });
  });

  it("hides the menus during onboarding but keeps the drag region", () => {
    useOnboardingStore.setState({ open: true });
    const { container } = render(
      <WindowTitleBar title="Spiral" handlers={handlers} />,
    );

    expect(screen.queryByRole("navigation")).toBeNull();
    expect(screen.queryByRole("button", { name: "File" })).toBeNull();
    expect(container.querySelector(".window-titlebar__title")).toBeNull();
    expect(
      container.querySelector('[data-tauri-drag-region="deep"]'),
    ).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Close" })).toBeInTheDocument();

    act(() => useOnboardingStore.setState({ open: false }));
    expect(screen.getByRole("button", { name: "File" })).toBeInTheDocument();
  });

  it("omits logo text when the app menu is present", () => {
    render(<WindowTitleBar title="Spiral" handlers={handlers} />);

    expect(
      screen.queryByText("Spiral", { selector: ".window-titlebar__title" }),
    ).toBeNull();
    expect(screen.getByRole("button", { name: "Spiral" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "File" })).toBeInTheDocument();
  });

  it("shows the window title when menus are hidden", () => {
    render(<WindowTitleBar title="Equalizer" />);

    expect(screen.getByText("Equalizer")).toHaveClass("window-titlebar__title");
    expect(screen.queryByRole("navigation")).toBeNull();
  });

  it("offers Connect a Device under File only when the build has devices", () => {
    const { unmount } = render(
      <WindowTitleBar title="Spiral" handlers={handlers} />,
    );
    fireEvent.click(screen.getByRole("button", { name: "File" }));
    expect(
      screen.queryByRole("menuitem", { name: "Connect a Device…" }),
    ).toBeNull();
    unmount();

    const connectDevice = vi.fn();
    render(
      <WindowTitleBar
        title="Spiral"
        handlers={{ ...handlers, connectDevice }}
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: "File" }));
    fireEvent.click(
      screen.getByRole("menuitem", { name: "Connect a Device…" }),
    );
    expect(connectDevice).toHaveBeenCalledTimes(1);
  });

  it("nests the dev labs under Developer → Labs", () => {
    render(
      <WindowTitleBar
        title="Spiral"
        handlers={{
          ...handlers,
          toggleIconLab: vi.fn(),
          toggleSoundLab: vi.fn(),
          toggleToastLab: vi.fn(),
        }}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: "Developer" }));
    expect(screen.queryByRole("menuitem", { name: "Icon Lab" })).toBeNull();

    fireEvent.keyDown(screen.getByRole("menuitem", { name: "Labs" }), {
      key: "Enter",
    });
    for (const name of ["Icon Lab", "Sound Lab", "Toast Lab"]) {
      expect(screen.getByRole("menuitem", { name })).toBeInTheDocument();
    }
  });

  it("inserts a blank CD and toggles quirks from Developer → CD Burner", () => {
    useDevCdBurnerStore.setState({ quirks: [], fast: false });
    const burner = {
      ...devCdBurner,
      insertBlankCd: vi.fn(async () => {}),
    };
    render(
      <WindowTitleBar
        title="Spiral"
        handlers={{ ...handlers, cdBurner: burner }}
      />,
    );
    const open = (name: string) =>
      fireEvent.keyDown(screen.getByRole("menuitem", { name }), {
        key: "Enter",
      });

    fireEvent.click(screen.getByRole("button", { name: "Developer" }));
    open("CD Burner");
    fireEvent.click(
      screen.getByRole("menuitemcheckbox", { name: "Fast Burns (10x)" }),
    );
    open("Quirks for the Next Disc");
    const quirk = screen.getByRole("menuitemcheckbox", {
      name: "Write Fails at 0:40",
    });
    fireEvent.click(quirk);
    // Still open, and ticked.
    expect(quirk).toHaveAttribute("aria-checked", "true");
    expect(useDevCdBurnerStore.getState()).toEqual({
      quirks: ["writeFails"],
      fast: true,
    });

    fireEvent.click(screen.getByRole("menuitem", { name: "Insert Blank CD" }));
    expect(burner.insertBlankCd).toHaveBeenCalledOnce();
  });
});
