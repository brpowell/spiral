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
import type {
  DeviceDownloads as Page,
  DownloadsQuery,
  DownloadTrack,
  PairedDevice,
  SwitchOnPreview,
  TrackDownloadStatus,
} from "@/types/libraryHost";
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
  return screen.getByText(title).closest('[role="listitem"]') as HTMLElement;
}

/** Gives the scroller a size, so the virtual list renders its rows. */
function mockScrollerSize() {
  const descriptors = (["offsetHeight", "offsetWidth"] as const).map(
    (name) =>
      [
        name,
        Object.getOwnPropertyDescriptor(HTMLElement.prototype, name),
      ] as const,
  );
  for (const [name, original] of descriptors) {
    Object.defineProperty(HTMLElement.prototype, name, {
      configurable: true,
      get() {
        if (this.classList.contains("test-scroller")) return 800;
        return original?.get?.call(this) ?? 0;
      },
    });
  }
  return () => {
    for (const [name, original] of descriptors) {
      if (original)
        Object.defineProperty(HTMLElement.prototype, name, original);
    }
  };
}

describe("DeviceDownloads", () => {
  let restoreScroller: () => void;
  afterEach(() => restoreScroller());

  beforeEach(() => {
    restoreScroller = mockScrollerSize();
    listeners.clear();
    rows = [
      track("a", "downloaded"),
      track("b", "queued"),
      track("c", "notDownloaded"),
      track("d", "notDownloaded"),
      track("e", "removing"),
      track("gone", "removing", { title: null, artist: null, album: null }),
    ];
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

  it("lists every track with its status on the device", async () => {
    renderPage();
    expect(await screen.findByText("Song a")).toBeInTheDocument();
    expect(
      within(rowFor("Song a")).getByText("Downloaded"),
    ).toBeInTheDocument();
    expect(within(rowFor("Song b")).getByText("Queued")).toBeInTheDocument();
    expect(
      within(rowFor("Song c")).getByText("Not downloaded"),
    ).toBeInTheDocument();
    // A track deleted from the library that the phone still holds.
    expect(
      within(rowFor("Deleted from your library")).getByText("Removing"),
    ).toBeInTheDocument();
    expect(screen.getByRole("switch")).not.toBeChecked();
  });

  it("filters by status", async () => {
    renderPage();
    await screen.findByText("Song a");
    fireEvent.click(screen.getByRole("tab", { name: /Not downloaded/ }));
    await waitFor(() => expect(screen.queryByText("Song a")).toBeNull());
    expect(screen.getByText("Song c")).toBeInTheDocument();
    expect(screen.getByText("Song d")).toBeInTheDocument();
    expect(getDeviceDownloads).toHaveBeenLastCalledWith("phone", {
      status: "notDownloaded",
      ranges: [{ offset: 0, limit: 200 }],
    });
  });

  it("shows the list when the phone reports before a new filter's answer", async () => {
    renderPage();
    await screen.findByText("Song a");
    // Hold the filter's first answer until after the event's reload.
    let release!: () => void;
    const held = new Promise<void>((resolve) => (release = resolve));
    vi.mocked(getDeviceDownloads).mockImplementationOnce(async (_id, query) => {
      await held;
      return answer(query);
    });
    fireEvent.click(screen.getByRole("tab", { name: /Not downloaded/ }));
    fireDownloadsChanged();
    expect(await screen.findByText("Song c")).toBeInTheDocument();
    await act(async () => release());
    expect(screen.getByText("Song d")).toBeInTheDocument();
    expect(screen.queryByText("Song a")).toBeNull();
  });

  it("clears the selection when the filter changes", async () => {
    renderPage();
    fireEvent.click(await screen.findByLabelText("Select Song a"));
    expect(screen.getByText("1 track selected")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("tab", { name: /Not downloaded/ }));
    fireEvent.click(await screen.findByLabelText("Select Song c"));
    expect(screen.getByText("1 track selected")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Remove/ })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Download 1 track" }));
    expect(editDeviceDownloads).toHaveBeenCalledWith("phone", {
      op: "pin",
      trackIds: ["c"],
    });
  });

  it("drops a selected track that leaves the filtered list", async () => {
    renderPage();
    await screen.findByText("Song a");
    fireEvent.click(screen.getByRole("tab", { name: /Not downloaded/ }));
    fireEvent.click(await screen.findByLabelText("Select Song c"));
    fireEvent.click(screen.getByLabelText("Select Song d"));
    // Sent from elsewhere: c is queued now, so it leaves this filter.
    rows = rows.map((row) =>
      row.id === "c" ? { ...row, status: "queued" } : row,
    );
    fireDownloadsChanged();
    await waitFor(() => expect(screen.queryByText("Song c")).toBeNull());
    expect(screen.getByText("1 track selected")).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "Download 1 track" }),
    ).toBeInTheDocument();
  });

  it("sends selected tracks as one batch", async () => {
    renderPage();
    fireEvent.click(await screen.findByLabelText("Select Song c"));
    fireEvent.click(screen.getByLabelText("Select Song d"));
    // Sending a track on its way off keeps it.
    fireEvent.click(screen.getByLabelText("Select Song e"));
    rows = rows.map((row) =>
      ["c", "d"].includes(row.id) ? { ...row, status: "queued" } : row,
    );
    fireEvent.click(screen.getByRole("button", { name: "Download 3 tracks" }));
    expect(editDeviceDownloads).toHaveBeenCalledWith("phone", {
      op: "pin",
      trackIds: ["c", "d", "e"],
    });
    // Queued until the phone confirms it.
    await waitFor(() =>
      expect(within(rowFor("Song c")).getByText("Queued")).toBeInTheDocument(),
    );
    expect(screen.queryByRole("button", { name: /Download/ })).toBeNull();
  });

  it("removes tracks, whether auto-download is on or off", async () => {
    auto = true;
    renderPage();
    fireEvent.click(await screen.findByLabelText("Select Song a"));
    fireEvent.click(screen.getByLabelText("Select Song b"));
    expect(screen.queryByRole("button", { name: /Download/ })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Remove 2 tracks" }));
    expect(editDeviceDownloads).toHaveBeenCalledWith("phone", {
      op: "exclude",
      trackIds: ["a", "b"],
    });
  });

  it("can't select a deleted track", async () => {
    renderPage();
    expect(
      await screen.findByLabelText("Select Deleted from your library"),
    ).toBeDisabled();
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
    await screen.findByText("Song b");
    rows = rows.map((row) =>
      row.id === "b" ? { ...row, status: "downloaded" } : row,
    );
    fireDownloadsChanged();
    await waitFor(() =>
      expect(
        within(rowFor("Song b")).getByText("Downloaded"),
      ).toBeInTheDocument(),
    );
  });

  it("says when changes wait for the phone to sync", async () => {
    renderPage();
    expect(
      await screen.findByText(
        "Queued and removing tracks change on Kitchen iPhone the next time it syncs.",
      ),
    ).toBeInTheDocument();
  });

  it("shows a failed edit", async () => {
    vi.mocked(editDeviceDownloads).mockRejectedValue({
      kind: "other",
      message: "disk full",
    });
    renderPage();
    fireEvent.click(await screen.findByLabelText("Select Song c"));
    fireEvent.click(screen.getByRole("button", { name: "Download 1 track" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("disk full");
  });
});
