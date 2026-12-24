import { fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import {
  resetCdBurningAvailableForTests,
  setCdBurningAvailableForTests,
} from "@/store/useCdBurningAvailableStore";
import { burnState } from "@/lib/cd/cdBurnTestState";
import { useBackgroundTasksStore } from "@/store/useBackgroundTasksStore";
import { useCdBurnListStore } from "@/store/useCdBurnListStore";
import { useCdBurnStore } from "@/store/useCdBurnStore";
import { useCdStore } from "@/store/useCdStore";
import type { CdDisc } from "@/types/cd";
import { usePlayerStore } from "@/store/usePlayerStore";
import type { Album } from "@/types/album";
import type { Playlist } from "@/types/playlist";
import type { Track } from "@/types/track";
import { useAlbumEditMenu } from "./useAlbumEditMenu";
import { usePlaylistSidebarMenu } from "./usePlaylistSidebarMenu";
import { useTrackMenu } from "./useTrackMenu";

const tracks = [
  { id: "1", title: "One", album: "A", filePath: "/1.flac" },
  { id: "2", title: "Two", album: "A", filePath: "/2.flac" },
] as Track[];

const album = {
  key: "a",
  title: "A",
  titleKnown: true,
  artist: "Band",
  artistKnown: true,
  tracks,
} as Album;

const playlist = {
  id: "p",
  title: "Mix",
  trackIds: ["2", "1"],
} as unknown as Playlist;

function TrackHarness() {
  const { onContextMenu, contextMenu } = useTrackMenu(tracks[0]);
  return (
    <>
      <div data-testid="target" onContextMenu={onContextMenu} />
      {contextMenu}
    </>
  );
}

function AlbumHarness() {
  const { onContextMenu, contextMenu } = useAlbumEditMenu(album);
  return (
    <>
      <div data-testid="target" onContextMenu={onContextMenu} />
      {contextMenu}
    </>
  );
}

function PlaylistHarness() {
  const { onContextMenu, contextMenu } = usePlaylistSidebarMenu(playlist);
  return (
    <>
      <div data-testid="target" onContextMenu={onContextMenu} />
      {contextMenu}
    </>
  );
}

const harnesses = [
  ["track", TrackHarness],
  ["album", AlbumHarness],
  ["playlist", PlaylistHarness],
] as const;

function openMenu() {
  fireEvent.contextMenu(screen.getByTestId("target"), {
    clientX: 10,
    clientY: 10,
  });
}

function shape() {
  return useCdBurnListStore
    .getState()
    .groups.map((group) => group.tracks.map((t) => t.trackId));
}

function toast() {
  const task = useBackgroundTasksStore
    .getState()
    .tasks.find((item) => item.key === "cd-added");
  return task && [task.label, task.detail];
}

/** A drive with a disc in it, blank unless said otherwise. */
function insert(state: CdDisc["state"] = "blank") {
  useCdStore.setState({
    drives: [{ id: "disk6", name: "Burner", hasDisc: true }],
    discsByDriveId: {
      disk6: { driveId: "disk6", state, tracks: [] } as CdDisc,
    },
  });
}

beforeEach(() => {
  usePlayerStore.setState({ library: tracks, selectedTrackIds: [] });
  useCdBurnListStore.getState().clear();
  useCdBurnStore.setState({ burn: null });
  useBackgroundTasksStore.setState({ tasks: [] });
  insert();
});

afterEach(() => {
  resetCdBurningAvailableForTests();
});

describe("Add to CD", () => {
  it.each(harnesses)("is hidden on the %s menu without the flag", (_, H) => {
    setCdBurningAvailableForTests(false);
    render(<H />);
    openMenu();
    expect(
      screen.queryByRole("menuitem", { name: /to CD/ }),
    ).not.toBeInTheDocument();
  });

  it.each(harnesses)(
    "is hidden on the %s menu with no blank disc in a drive",
    (_, H) => {
      setCdBurningAvailableForTests(true);
      insert("audio");
      render(<H />);
      openMenu();
      expect(
        screen.queryByRole("menuitem", { name: /to CD/ }),
      ).not.toBeInTheDocument();
    },
  );

  it("is hidden while a disc burns", () => {
    setCdBurningAvailableForTests(true);
    useCdBurnStore.setState({ burn: burnState() });
    render(<TrackHarness />);
    openMenu();
    expect(
      screen.queryByRole("menuitem", { name: /to CD/ }),
    ).not.toBeInTheDocument();
  });

  it("adds a track as a group of its own", () => {
    setCdBurningAvailableForTests(true);
    render(<TrackHarness />);
    openMenu();
    fireEvent.click(screen.getByRole("menuitem", { name: "Add to CD" }));
    expect(shape()).toEqual([["1"]]);
    expect(toast()).toEqual(["Added to CD for burning", "One"]);
  });

  it("comes after Add to Playlist on the track menu", () => {
    setCdBurningAvailableForTests(true);
    render(<TrackHarness />);
    openMenu();
    const names = screen
      .getAllByRole("menuitem")
      .map((item) => item.textContent);
    expect(names.indexOf("Add to CD")).toBe(
      names.indexOf("Add to Playlist") + 1,
    );
  });

  it("adds an album whole, as one group", () => {
    setCdBurningAvailableForTests(true);
    render(<AlbumHarness />);
    openMenu();
    fireEvent.click(screen.getByRole("menuitem", { name: "Add to CD" }));
    expect(shape()).toEqual([["1", "2"]]);
    expect(toast()).toEqual(["Added to CD for burning", "2 tracks"]);
    expect(useCdBurnListStore.getState().groups[0]).toMatchObject({
      kind: "album",
      title: "A",
      performer: "Band",
    });
  });

  it("adds a playlist whole, in playlist order", () => {
    setCdBurningAvailableForTests(true);
    render(<PlaylistHarness />);
    openMenu();
    fireEvent.click(screen.getByRole("menuitem", { name: "Add to CD" }));
    expect(shape()).toEqual([["2", "1"]]);
    expect(toast()).toEqual(["Added to CD for burning", "2 tracks"]);
    expect(useCdBurnListStore.getState().groups[0]).toMatchObject({
      kind: "playlist",
      title: "Mix",
    });
  });
});
