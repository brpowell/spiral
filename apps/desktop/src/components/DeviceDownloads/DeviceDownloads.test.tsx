import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { createRef } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { editDeviceDownloads, getDeviceDownloads } from "@/lib/tauri";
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
import { DeviceDownloads, readAllDownloads } from "./DeviceDownloads";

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
  editDeviceDownloads: vi.fn(),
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
  return render(
    <div ref={scrollRef} className="test-scroller">
      <DeviceDownloads device={device} scrollRef={scrollRef} />
    </div>,
  );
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
  afterEach(() => usePlayerStore.setState({ library: [] }));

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
      excluded: 37,
      tracks: 120,
      bytes: 6_200_000_000,
      tracksWithExcluded: 157,
      bytesWithExcluded: 8_100_000_000,
    };
    vi.mocked(getDeviceDownloads).mockReset();
    vi.mocked(getDeviceDownloads).mockImplementation(async (_id, query) =>
      answer(query),
    );
    vi.mocked(editDeviceDownloads).mockReset();
    vi.mocked(editDeviceDownloads).mockResolvedValue(true);
  });

  it("lists only the tracks on the device, in the track list", async () => {
    renderPage();
    expect(await screen.findByText("Song a")).toBeInTheDocument();
    // An older version is still on the phone until it syncs.
    expect(screen.getByText("Song f")).toBeInTheDocument();
    // Not there yet, never sent, on its way off, or deleted from the library.
    for (const title of ["Song b", "Song c", "Song d", "Song e"]) {
      expect(screen.queryByText(title)).toBeNull();
    }
    expect(screen.getAllByRole("option")).toHaveLength(2);
    // Size is a column, read from the library track.
    expect(within(rowFor("Song a")).getByText("5 MB")).toBeInTheDocument();
    // No status column, check column or tabs.
    expect(screen.queryByRole("checkbox")).toBeNull();
    expect(screen.queryByRole("tab")).toBeNull();
    expect(screen.getByRole("switch")).not.toBeChecked();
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

  describe("switching on", () => {
    it("names the size, free space and the tracks removed earlier", async () => {
      renderPage();
      fireEvent.click(await screen.findByRole("switch"));
      const dialog = await screen.findByRole("dialog");
      expect(dialog).toHaveTextContent(
        "120 tracks (6.2 GB) will download to Kitchen iPhone. It has 20 GB free.",
      );
      expect(dialog).toHaveTextContent(
        "37 tracks you removed earlier will stay off this device.",
      );
      const include = within(dialog).getByRole("checkbox", {
        name: "Include them too",
      });
      expect(include).not.toBeChecked();
      fireEvent.click(within(dialog).getByRole("button", { name: "Turn on" }));
      expect(editDeviceDownloads).toHaveBeenCalledWith("phone", {
        op: "switchOn",
        clearExclusions: false,
      });
    });

    it("includes the removed tracks when asked", async () => {
      renderPage();
      fireEvent.click(await screen.findByRole("switch"));
      const dialog = await screen.findByRole("dialog");
      fireEvent.click(
        within(dialog).getByRole("checkbox", { name: "Include them too" }),
      );
      expect(dialog).toHaveTextContent("157 tracks (8.1 GB)");
      fireEvent.click(within(dialog).getByRole("button", { name: "Turn on" }));
      expect(editDeviceDownloads).toHaveBeenCalledWith("phone", {
        op: "switchOn",
        clearExclusions: true,
      });
    });

    it("warns when it won't fit and leaves out the excluded line when none", async () => {
      switchOn = { ...switchOn, excluded: 0 };
      renderPage({ ...phone, freeBytes: 1_000_000_000 });
      fireEvent.click(await screen.findByRole("switch"));
      const dialog = await screen.findByRole("dialog");
      expect(dialog).toHaveTextContent(
        "That's more than the space Kitchen iPhone has free.",
      );
      expect(within(dialog).queryByRole("checkbox")).toBeNull();
    });

    it("does nothing when cancelled", async () => {
      renderPage();
      fireEvent.click(await screen.findByRole("switch"));
      const dialog = await screen.findByRole("dialog");
      fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
      expect(editDeviceDownloads).not.toHaveBeenCalled();
      expect(screen.getByRole("switch")).not.toBeChecked();
    });
  });

  describe("switching off", () => {
    beforeEach(() => {
      auto = true;
    });

    it("keeps downloaded files by default", async () => {
      renderPage();
      const toggle = await screen.findByRole("switch");
      await waitFor(() => expect(toggle).toBeChecked());
      fireEvent.click(toggle);
      const dialog = await screen.findByRole("dialog");
      expect(dialog).toHaveTextContent(
        "What should happen to the tracks already on Kitchen iPhone?",
      );
      const buttons = within(dialog).getAllByRole("button");
      // The primary, last button is Keep.
      expect(buttons[buttons.length - 1]).toHaveTextContent(
        "Keep downloaded files",
      );
      fireEvent.click(buttons[buttons.length - 1]);
      expect(editDeviceDownloads).toHaveBeenCalledWith("phone", {
        op: "switchOff",
        keep: true,
      });
    });

    it("can remove all", async () => {
      renderPage();
      const toggle = await screen.findByRole("switch");
      await waitFor(() => expect(toggle).toBeChecked());
      fireEvent.click(toggle);
      const dialog = await screen.findByRole("dialog");
      fireEvent.click(
        within(dialog).getByRole("button", { name: "Remove all" }),
      );
      expect(editDeviceDownloads).toHaveBeenCalledWith("phone", {
        op: "switchOff",
        keep: false,
      });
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

  it("shows a failed edit", async () => {
    vi.mocked(editDeviceDownloads).mockRejectedValue({
      kind: "other",
      message: "disk full",
    });
    renderPage();
    fireEvent.click(await screen.findByRole("switch"));
    const dialog = await screen.findByRole("dialog");
    fireEvent.click(within(dialog).getByRole("button", { name: "Turn on" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("disk full");
  });
});
