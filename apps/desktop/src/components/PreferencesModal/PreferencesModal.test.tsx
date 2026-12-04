import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { useLibrarySettingsStore } from "@/store/useLibrarySettingsStore";
import { resetDevicesAvailableForTests } from "@/store/useDevicesAvailableStore";
import type { LibrarySettings } from "@/types/library";
import { PreferencesModal } from "./PreferencesModal";

const tauri = vi.hoisted(() => ({ getDevicesAvailable: vi.fn() }));

vi.mock("@/lib/tauri", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/tauri")>()),
  getDevicesAvailable: tauri.getDevicesAvailable,
}));
vi.mock("./DevicesSection", () => ({
  DevicesSection: () => <div data-testid="devices-section" />,
}));
vi.mock("./SourcesSection", () => ({ SourcesSection: () => null }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn().mockResolvedValue(() => {}),
}));

const settings: LibrarySettings = {
  libraryRoot: "/Users/me/Music/Spiral",
  mediaFolder: "/Users/me/Music/Spiral/Tracks",
  artworkFolder: "/Users/me/Music/Spiral/Artwork",
  databasePath: "/Users/me/Music/Spiral/Library.db",
  defaultOrganizePathFormat: "{artist}/{album}/{track} {title}",
  cdMetadataFetchMode: "ask",
  cdImportProfileId: "flac",
  defaultLibraryRoot: "/Users/me/Music/Spiral",
  listeningHistoryEnabled: true,
  lyricsSidecarSyncEnabled: false,
  lyricsAutoFetchInLightbox: false,
  automaticUpdateChecksEnabled: false,
  automaticItemUpdateChecksEnabled: false,
};

async function openPreferences() {
  useLibrarySettingsStore.setState({ settings });
  render(<PreferencesModal />);
  await act(async () => {
    useLibrarySettingsStore.getState().openPreferences("devices");
  });
}

function sidebar() {
  return within(screen.getByRole("complementary", { name: /categories/i }));
}

describe("PreferencesModal › Devices", () => {
  beforeEach(() => {
    resetDevicesAvailableForTests();
    tauri.getDevicesAvailable.mockReset();
    useLibrarySettingsStore.setState({
      preferencesOpen: false,
      preferencesFocusSection: null,
    });
  });

  it("leaves Devices out when the backend says the build doesn't ship it", async () => {
    tauri.getDevicesAvailable.mockResolvedValue(false);
    await openPreferences();

    expect(tauri.getDevicesAvailable).toHaveBeenCalled();
    expect(sidebar().getByText("Library")).toBeInTheDocument();
    expect(sidebar().queryByText("Devices")).not.toBeInTheDocument();
    // Even asked to open on Devices, it shows no Devices section.
    expect(screen.queryByTestId("devices-section")).not.toBeInTheDocument();
  });

  it("lists and shows Devices when the backend says it's available", async () => {
    tauri.getDevicesAvailable.mockResolvedValue(true);
    await openPreferences();

    expect(await screen.findByTestId("devices-section")).toBeInTheDocument();
    fireEvent.click(sidebar().getByText("Library"));
    expect(screen.queryByTestId("devices-section")).not.toBeInTheDocument();
    fireEvent.click(sidebar().getByText("Devices"));
    expect(screen.getByTestId("devices-section")).toBeInTheDocument();
  });

  it("shows nothing for Devices when the check fails", async () => {
    tauri.getDevicesAvailable.mockRejectedValue(new Error("no backend"));
    vi.spyOn(console, "error").mockImplementation(() => {});
    await openPreferences();

    expect(sidebar().queryByText("Devices")).not.toBeInTheDocument();
    expect(screen.queryByTestId("devices-section")).not.toBeInTheDocument();
  });
});
