import { fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it } from "vitest";
import { useCdBurnListStore } from "@/store/useCdBurnListStore";
import type { CdDisc } from "@/types/cd";
import type { Track } from "@/types/track";
import { CdBurnList } from "./CdBurnList";

function track(id: string, durationSeconds: number): Track {
  return {
    id,
    title: `Song ${id}`,
    artist: "Artist",
    album: "Album",
    albumArtist: "Band",
    durationSeconds,
    filePath: `/music/${id}.flac`,
  } as Track;
}

function blankDisc(freeSeconds: number): CdDisc {
  return {
    driveId: "d",
    state: "blank",
    freeSectors: freeSeconds * 75,
    tracks: [],
  };
}

beforeEach(() => {
  const store = useCdBurnListStore.getState();
  store.clear();
  store.addGroup({
    kind: "album",
    title: "Album",
    performer: "Band",
    tracks: [track("1", 100), track("2", 50)],
  });
  store.addTracks([track("3", 30)]);
});

describe("CdBurnList", () => {
  it("shows tracks with their start on the disc and a group header", () => {
    render(<CdBurnList disc={blankDisc(4800)} />);
    expect(screen.getByText("Gapless · 2 tracks")).toBeInTheDocument();
    expect(screen.getByLabelText("CD-Text title for track 3")).toHaveValue(
      "Song 3",
    );
    // 2 s pregap + 100 + 50, then another 2 s before the next group.
    expect(screen.getByText("2:34")).toBeInTheDocument();
    expect(screen.getByText("3 tracks · 3:04")).toBeInTheDocument();
    expect(screen.getByRole("meter")).toBeInTheDocument();
  });

  it("warns when the list doesn't fit, and keeps Burn disabled", () => {
    render(<CdBurnList disc={blankDisc(120)} />);
    expect(screen.getByRole("alert")).toHaveTextContent("1:04 too long");
    expect(screen.getByRole("button", { name: "Burn" })).toBeDisabled();
  });

  it("removes a track with the Delete key", () => {
    render(<CdBurnList disc={blankDisc(4800)} />);
    const row = screen
      .getByLabelText("CD-Text title for track 1")
      .closest("li")!;
    fireEvent.keyDown(row, { key: "Delete" });
    expect(
      useCdBurnListStore
        .getState()
        .groups.map((g) => g.tracks.map((t) => t.trackId)),
    ).toEqual([["2"], ["3"]]);
  });

  it("removes a track with its button", () => {
    render(<CdBurnList disc={blankDisc(4800)} />);
    fireEvent.click(
      screen.getByRole("button", {
        name: "Remove track 3 from the burn list",
      }),
    );
    expect(useCdBurnListStore.getState().groups).toHaveLength(1);
  });

  it("edits CD-Text for the burn only", () => {
    render(<CdBurnList disc={blankDisc(4800)} />);
    expect(screen.getByLabelText("Disc title")).toHaveValue("Album");
    fireEvent.change(screen.getByLabelText("CD-Text title for track 1"), {
      target: { value: "Edited" },
    });
    const edited = useCdBurnListStore.getState().groups[0].tracks[0];
    expect(edited).toMatchObject({ title: "Song 1", cdTextTitle: "Edited" });
  });

  it("explains a blank disc is needed and stays editable without one", () => {
    render(
      <CdBurnList
        disc={null}
        notice="Insert a blank CD-R to burn this list."
      />,
    );
    expect(
      screen.getByText("Insert a blank CD-R to burn this list."),
    ).toBeInTheDocument();
    expect(screen.queryByRole("meter")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Burn" })).toBeDisabled();
    expect(screen.getByLabelText("CD-Text title for track 1")).toBeEnabled();
  });
});
