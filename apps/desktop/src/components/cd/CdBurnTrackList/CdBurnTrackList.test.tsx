import { fireEvent, render, screen, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { burnState } from "@/lib/cd/cdBurnTestState";
import { useCdBurnListStore } from "@/store/useCdBurnListStore";
import { useCdBurnStore } from "@/store/useCdBurnStore";
import { usePlayerStore } from "@/store/usePlayerStore";
import type { Track } from "@/types/track";
import { CdBurnTrackList } from "./CdBurnTrackList";

// Grouping keys come from Rust; the rows don't need them here.
vi.mock("@/hooks/useTagGroupKeys", () => ({
  useTagGroupKeys: () => new Map(),
}));

function track(id: string): Track {
  return {
    id,
    title: `Song ${id}`,
    artist: "Artist",
    album: "Album",
    albumArtist: "Band",
    durationSeconds: 60,
    filePath: `/music/${id}.flac`,
  } as Track;
}

function titles() {
  return useCdBurnListStore
    .getState()
    .groups.flatMap((group) => group.tracks.map((t) => t.trackId));
}

function row(title: string): HTMLElement {
  return screen.getByText(title).closest(".track-list__row") as HTMLElement;
}

beforeEach(() => {
  usePlayerStore.setState({ selectedTrackIds: [], library: [] });
  useCdBurnStore.setState(useCdBurnStore.getInitialState());
  const store = useCdBurnListStore.getState();
  store.clear();
  store.addGroup({
    kind: "album",
    title: "Album",
    performer: "Band",
    tracks: [track("1"), track("2")],
  });
  store.addTracks([track("3")]);
});

describe("CdBurnTrackList", () => {
  it("numbers rows in disc order", () => {
    render(<CdBurnTrackList />);
    expect(within(row("Song 3")).getByText("3")).toBeInTheDocument();
  });

  it("removes the focused row with the Delete key", () => {
    render(<CdBurnTrackList />);
    fireEvent.keyDown(row("Song 2"), { key: "Delete" });
    expect(titles()).toEqual(["1", "3"]);
  });

  it("removes the selection from the row menu", () => {
    const [first, second] = useCdBurnListStore.getState().groups[0].tracks;
    usePlayerStore.setState({
      selectedTrackIds: [first.entryId, second.entryId],
    });
    render(<CdBurnTrackList />);
    fireEvent.contextMenu(row("Song 1"), { clientX: 10, clientY: 10 });
    fireEvent.click(screen.getByRole("menuitem", { name: "Remove 2 from CD" }));
    expect(titles()).toEqual(["3"]);
  });

  it("can't be changed while another drive burns it", () => {
    useCdBurnStore.setState({ burn: burnState() });
    render(<CdBurnTrackList />);
    fireEvent.keyDown(row("Song 2"), { key: "Delete" });
    fireEvent.contextMenu(row("Song 1"), { clientX: 10, clientY: 10 });
    expect(screen.queryByRole("menuitem")).toBeNull();
    expect(titles()).toEqual(["1", "2", "3"]);
  });

  it("shows how far a burn got, and can't be changed meanwhile", () => {
    render(<CdBurnTrackList burn={burnState()} />);
    expect(
      within(row("Song 1")).getByLabelText("Imported"),
    ).toBeInTheDocument();
    expect(row("Song 2")).toHaveClass("track-list__row--importing");
    expect(row("Song 3")).toHaveClass("track-list__row--importing");
    fireEvent.keyDown(row("Song 2"), { key: "Delete" });
    fireEvent.contextMenu(row("Song 1"), { clientX: 10, clientY: 10 });
    expect(screen.queryByRole("menuitem")).toBeNull();
    expect(titles()).toEqual(["1", "2", "3"]);
  });

  it("asks for tracks when the list is empty", () => {
    useCdBurnListStore.getState().clear();
    render(<CdBurnTrackList />);
    expect(
      screen.getByText(/to add it to a CD for burning/),
    ).toBeInTheDocument();
  });
});
