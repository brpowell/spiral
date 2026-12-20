// @vitest-environment happy-dom
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { CdDisc } from "@/types/cd";

const {
  mockGetDiscInfo,
  mockGetDiscCdText,
  mockGetDiscMetadataOverride,
  mockLookupDiscMetadata,
  mockPeekDiscMetadataCache,
  mockStopCdPlaybackForDrive,
} = vi.hoisted(() => ({
  mockGetDiscInfo: vi.fn(),
  mockGetDiscCdText: vi.fn(async () => null),
  mockGetDiscMetadataOverride: vi.fn(async () => null),
  mockLookupDiscMetadata: vi.fn(),
  mockPeekDiscMetadataCache: vi.fn(async () => ({
    lookup: { candidates: [] },
    needsNetworkFetch: false,
  })),
  mockStopCdPlaybackForDrive: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async () => () => {}),
}));

vi.mock("@/lib/tauri", () => ({
  ejectCdDisc: vi.fn(),
  getDiscCdText: mockGetDiscCdText,
  getDiscInfo: mockGetDiscInfo,
  getDiscMetadataOverride: mockGetDiscMetadataOverride,
  saveDiscMetadataOverride: vi.fn(),
  clearDiscMetadataOverride: vi.fn(),
  listCdDrives: vi.fn(async () => []),
  lookupDiscMetadata: mockLookupDiscMetadata,
  peekDiscMetadataCache: mockPeekDiscMetadataCache,
  probeCdDrive: vi.fn(),
  saveDiscMetadataPreference: vi.fn(),
}));

vi.mock("@/lib/cd/cdMetadataFetch", () => ({
  startCdHeroArtFetch: vi.fn(),
  startCdMetadataFetch: vi.fn(),
}));

vi.mock("@/lib/cd/cdPlaybackArt", () => ({
  syncCdHeroArtToPlayback: vi.fn(),
}));

vi.mock("@/lib/activity/activityLog", () => ({
  logActivity: vi.fn(),
}));

vi.mock("@/lib/network", () => ({
  isNetworkLikelyAvailable: () => true,
}));

vi.mock("@/lib/cd/cdImportGuard", () => ({
  isCdImportBlockingPlayback: () => false,
}));

vi.mock("@/lib/cd/cdActivePlaybackDisc", () => ({
  discFromActivePlayback: () => null,
}));

vi.mock("./useLibrarySettingsStore", () => ({
  useLibrarySettingsStore: {
    getState: () => ({
      settings: { cdMetadataFetchMode: "always" },
      saveLibrarySettings: vi.fn(),
    }),
  },
}));

vi.mock("./useNavigationStore", () => ({
  useNavigationStore: {
    getState: () => ({ cdDriveId: null, closeCdDrive: vi.fn() }),
  },
}));

vi.mock("./usePlayerStore", () => ({
  usePlayerStore: {
    getState: () => ({
      cdDriveId: null,
      currentPlayable: null,
      playbackState: "stopped",
      stopCdPlaybackForDrive: mockStopCdPlaybackForDrive,
    }),
  },
}));

import { useCdStore } from "./useCdStore";

const DRIVE_ID = "disk4";

const blankDisc: CdDisc = {
  driveId: DRIVE_ID,
  state: "blank",
  freeSectors: 359_849,
  rewritable: false,
  tracks: [],
};

const audioDisc: CdDisc = {
  driveId: DRIVE_ID,
  state: "audio",
  discId: "audio-disc",
  tracks: [{ number: 1, title: "Track 1", durationSeconds: 180 }],
};

async function flush(): Promise<void> {
  for (let i = 0; i < 5; i += 1) await Promise.resolve();
}

describe("useCdStore with a blank disc", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    useCdStore.setState({
      drives: [{ id: DRIVE_ID, name: "USB SuperDrive", hasDisc: true }],
      discsByDriveId: {},
      metadataByDriveId: {},
      metadataCandidatesByDriveId: {},
      metadataFetchedDiscIdByDriveId: {},
      overridesByDriveId: {},
      metadataPickDriveId: null,
      metadataFetchPromptDriveId: null,
      metadataFetchPromptQueue: [],
      heroArtByDriveId: {},
      loadingDriveIds: new Set(),
      cdtextLoadingDriveIds: new Set(),
      cdtextAttemptedDriveIds: new Set(),
      ejectingDriveIds: new Set(),
      initialized: true,
    });
  });

  it("never reads CD-Text or looks up metadata for a blank disc", async () => {
    mockGetDiscInfo.mockResolvedValue(blankDisc);

    const loaded = await useCdStore.getState().loadDisc(DRIVE_ID);
    await useCdStore.getState().loadDiscMetadata(DRIVE_ID, { force: true });
    await flush();

    expect(loaded).toEqual(blankDisc);
    expect(useCdStore.getState().discsByDriveId[DRIVE_ID]).toEqual(blankDisc);
    expect(mockPeekDiscMetadataCache).not.toHaveBeenCalled();
    expect(mockLookupDiscMetadata).not.toHaveBeenCalled();
    expect(mockGetDiscCdText).not.toHaveBeenCalled();
    expect(mockGetDiscMetadataOverride).not.toHaveBeenCalled();
  });

  it("still looks up an audio disc", async () => {
    mockGetDiscInfo.mockResolvedValue(audioDisc);

    await useCdStore.getState().loadDisc(DRIVE_ID);
    await flush();

    expect(mockPeekDiscMetadataCache).toHaveBeenCalledTimes(1);
    expect(mockGetDiscCdText).toHaveBeenCalledTimes(1);
  });

  it("drops the previous disc's metadata when a blank disc replaces it", async () => {
    useCdStore.setState({
      discsByDriveId: { [DRIVE_ID]: audioDisc },
      metadataByDriveId: {
        [DRIVE_ID]: { album: "Old Album", tracks: [] },
      },
    });
    mockGetDiscInfo.mockResolvedValue(blankDisc);

    await useCdStore.getState().loadDisc(DRIVE_ID, { force: true });

    expect(useCdStore.getState().metadataByDriveId[DRIVE_ID]).toBeUndefined();
    expect(mockStopCdPlaybackForDrive).toHaveBeenCalledWith(DRIVE_ID);
  });
});
