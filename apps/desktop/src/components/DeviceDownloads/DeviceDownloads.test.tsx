import { act, render, screen, waitFor, within } from "@testing-library/react";
import { createRef } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { getDeviceDownloads } from "@/lib/tauri";
import {
  resetConnectedDevicesForTests,
  useConnectedDevicesStore,
} from "@/store/useConnectedDevicesStore";
import { usePlayerStore } from "@/store/usePlayerStore";
import type { Track } from "@/types/track";
import type {
  DeviceDownloads as Page,
  DownloadsQuery,
  DownloadTrack,
  PairedDevice,
  SwitchOnPreview,
  TrackDownloadStatus,
} from "@/types/libraryHost";
import {
  readAllDownloads,
  useDeviceDownloads,
} from "@/hooks/useDeviceDownloads";
import { DeviceDownloads } from "./DeviceDownloads";

const listeners = vi.hoisted(() => new Map<string, () => void>());

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn((event: string, handler: () => void) => {
    listeners.set(event, handler);
    // A late unsubscribe leaves a newer handler alone.
    return Promise.resolve(() => {
      if (listeners.get(event) === handler) listeners.delete(event);
    });
  }),
}));

vi.mock("@/lib/tauri", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/tauri")>()),
  getDeviceDownloads: vi.fn(),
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
  shape: null,
};

function track(
  id: string,
  status: TrackDownloadStatus,
  extra: Partial<DownloadTrack> = {},
): DownloadTrack {
  return {
    id,
    title: `Song ${id}`,
    artist: "Artist",
    album: "Album",
    fileSize: 5_000_000,
    status,
    ...extra,
  };
}

/** The library track behind a row, as the player store holds it. */
function libraryTrack(row: DownloadTrack): Track {
  return {
    id: row.id,
    title: row.title ?? "",
    artist: row.artist,
    album: row.album,
    albumArtist: null,
    trackNumber: null,
    totalTracks: null,
    discNumber: null,
    totalDiscs: null,
    year: null,
    genre: null,
    durationSeconds: 200,
    sampleRate: null,
    bitrate: null,
    codec: null,
    filePath: `/music/${row.id}.flac`,
    artPath: null,
    dateAdded: "2026-01-01T00:00:00Z",
    playCount: 0,
    lastPlayedAt: null,
    rating: 0,
    fileSize: row.fileSize,
  };
}

/** What the fake host holds; tests change it and fire the event. */
let rows: DownloadTrack[];
let auto: boolean;
let switchOn: SwitchOnPreview;

function answer(query: DownloadsQuery): Page {
  const counts = {
    downloaded: 0,
    queued: 0,
    removing: 0,
    outOfDate: 0,
    notDownloaded: 0,
  };
  for (const row of rows) counts[row.status] += 1;
  const matching = rows.filter(
    (row) => query.status == null || row.status === query.status,
  );
  return {
    auto,
    counts,
    total: matching.length,
    pages: query.ranges.map(({ offset, limit }) => ({
      offset,
      tracks: matching.slice(offset, offset + limit),
    })),
    switchOn,
  };
}

function renderPage(device: PairedDevice = phone) {
  const scrollRef = createRef<HTMLDivElement>();
  function Page() {
    const downloads = useDeviceDownloads(device.id);
    return (
      <div ref={scrollRef} className="test-scroller">
        <DeviceDownloads
          device={device}
          downloads={downloads}
          scrollRef={scrollRef}
        />
      </div>
    );
  }
  return render(<Page />);
}

function fireDownloadsChanged() {
  const handler = listeners.get("library-host://downloads");
  expect(handler).toBeDefined();
  act(() => handler!());
}

function rowFor(title: string): HTMLElement {
  return screen
    .getAllByText(title)[0]
    .closest('[role="option"]') as HTMLElement;
}

describe("DeviceDownloads", () => {
  afterEach(() => {
    usePlayerStore.setState({ library: [] });
    resetConnectedDevicesForTests();
  });

  beforeEach(() => {
    listeners.clear();
    rows = [
      track("a", "downloaded"),
      track("b", "queued"),
      track("c", "notDownloaded"),
      track("d", "notDownloaded"),
      track("e", "removing"),
      track("f", "outOfDate"),
      track("gone", "removing", { title: null, artist: null, album: null }),
    ];
    // The deleted track isn't in the library.
    usePlayerStore.setState({
      library: rows.filter((row) => row.title != null).map(libraryTrack),
    });
    auto = false;
    switchOn = {
      tracks: 120,
      bytes: 6_200_000_000,
    };
    vi.mocked(getDeviceDownloads).mockReset();
    vi.mocked(getDeviceDownloads).mockImplementation(async (_id, query) =>
      answer(query),
    );
  });

  it("lists the tracks on the device or on their way, in the track list", async () => {
    renderPage();
    expect(await screen.findByText("Song a")).toBeInTheDocument();
    // An older version is still on the phone until it syncs.
    expect(screen.getByText("Song f")).toBeInTheDocument();
    expect(screen.getByText("Song b")).toBeInTheDocument();
    // Never sent, on its way off, or deleted from the library.
    for (const title of ["Song c", "Song d", "Song e"]) {
      expect(screen.queryByText(title)).toBeNull();
    }
    expect(screen.getAllByRole("option")).toHaveLength(3);
    // Size is a column, read from the library track.
    expect(within(rowFor("Song a")).getByText("5 MB")).toBeInTheDocument();
    // No status column, check column or tabs.
    expect(screen.queryByRole("checkbox")).toBeNull();
    expect(screen.queryByRole("tab")).toBeNull();
  });

  it("greys out tracks on their way until the device has them", async () => {
    renderPage();
    await screen.findByText("Song b");
    const greyed = (title: string) =>
      rowFor(title).classList.contains("track-list__row--transfer");
    const icon = (title: string, label: string) =>
      within(rowFor(title)).queryByLabelText(label);
    expect(greyed("Song a")).toBe(false);
    // Not sent yet, or an older version the device is to replace.
    for (const title of ["Song b", "Song f"]) {
      expect(greyed(title)).toBe(true);
      expect(icon(title, "Waiting to sync")).toBeInTheDocument();
    }

    // "a" is there already: sending it again changes nothing.
    act(() =>
      useConnectedDevicesStore.setState({
        downloading: { [phone.id]: new Set(["a", "b"]) },
      }),
    );
    expect(icon("Song b", "Downloading to device")).toBeInTheDocument();
    expect(icon("Song f", "Waiting to sync")).toBeInTheDocument();
    expect(greyed("Song a")).toBe(false);

    rows = rows.map((row) =>
      row.id === "b" ? { ...row, status: "downloaded" } : row,
    );
    fireDownloadsChanged();
    await waitFor(() => expect(greyed("Song b")).toBe(false));
    expect(icon("Song b", "Downloading to device")).toBeNull();
  });

  it("says when nothing is on the device", async () => {
    rows = [track("c", "notDownloaded")];
    renderPage();
    expect(
      await screen.findByText("Nothing is on Kitchen iPhone yet."),
    ).toBeInTheDocument();
  });

  it("virtualizes a long list in the page's scroller", async () => {
    rows = Array.from({ length: 500 }, (_, i) =>
      track(String(i), "downloaded"),
    );
    usePlayerStore.setState({ library: rows.map(libraryTrack) });
    // An 800px page: only the rows in view (and a few past) render.
    const sizes = (["offsetHeight", "offsetWidth"] as const).map(
      (name) =>
        [
          name,
          Object.getOwnPropertyDescriptor(HTMLElement.prototype, name),
        ] as const,
    );
    for (const [name, original] of sizes) {
      Object.defineProperty(HTMLElement.prototype, name, {
        configurable: true,
        get() {
          if (this.classList.contains("test-scroller")) return 800;
          return original?.get?.call(this) ?? 0;
        },
      });
    }
    try {
      renderPage();
      expect(await screen.findByText("Song 0")).toBeInTheDocument();
      const shown = screen.getAllByRole("option").length;
      expect(shown).toBeGreaterThan(0);
      expect(shown).toBeLessThan(100);
    } finally {
      for (const [name, original] of sizes) {
        if (original)
          Object.defineProperty(HTMLElement.prototype, name, original);
      }
    }
  });

  it("reads a library bigger than one read in several", async () => {
    rows = Array.from({ length: 64_001 }, (_, i) =>
      track(String(i), "notDownloaded"),
    );
    const all = await readAllDownloads("phone");
    expect(all?.rows).toHaveLength(64_001);
    expect(getDeviceDownloads).toHaveBeenCalledTimes(2);
    expect(vi.mocked(getDeviceDownloads).mock.calls[1][1].ranges[0]).toEqual({
      offset: 64_000,
      limit: 1000,
    });
  });

  it("updates live when the phone reports", async () => {
    renderPage();
    await screen.findByText("Song a");
    rows = rows.map((row) =>
      row.id === "b"
        ? { ...row, status: "downloaded" }
        : row.id === "a"
          ? { ...row, status: "removing" }
          : row,
    );
    fireDownloadsChanged();
    expect(await screen.findByText("Song b")).toBeInTheDocument();
    await waitFor(() => expect(screen.queryByText("Song a")).toBeNull());
  });

  it("says why it couldn't load", async () => {
    vi.mocked(getDeviceDownloads).mockRejectedValue({
      kind: "other",
      message: "disk full",
    });
    renderPage();
    expect(await screen.findByRole("alert")).toHaveTextContent("disk full");
  });
});
