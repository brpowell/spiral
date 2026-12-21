import { fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { useCdBurnListStore } from "@/store/useCdBurnListStore";
import type { Track } from "@/types/track";
import { CdBurnTextDialog } from "./CdBurnTextDialog";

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

beforeEach(() => {
  const store = useCdBurnListStore.getState();
  store.clear();
  store.addGroup({
    kind: "album",
    title: "Album",
    performer: "Band",
    tracks: [track("1"), track("2")],
  });
});

describe("CdBurnTextDialog", () => {
  it("starts from the first group's album and artist", () => {
    render(<CdBurnTextDialog open onClose={() => {}} />);
    expect(screen.getByLabelText("Disc title")).toHaveValue("Album");
    expect(screen.getByLabelText("Disc artist")).toHaveValue("Band");
    expect(screen.getByLabelText("Title of track 2")).toHaveValue("Song 2");
  });

  it("saves edits to the burn list only, and only what changed", () => {
    const onClose = vi.fn();
    render(<CdBurnTextDialog open onClose={onClose} />);
    fireEvent.change(screen.getByLabelText("Disc title"), {
      target: { value: "My Mix" },
    });
    fireEvent.change(screen.getByLabelText("Title of track 1"), {
      target: { value: "Renamed" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));

    const state = useCdBurnListStore.getState();
    expect(state.discTitle).toBe("My Mix");
    expect(state.discPerformer).toBeNull();
    expect(state.groups[0].tracks[0]).toMatchObject({
      title: "Song 1",
      cdTextTitle: "Renamed",
    });
    expect(state.groups[0].tracks[1].cdTextTitle).toBeNull();
    expect(onClose).toHaveBeenCalled();
  });

  it("goes back to the default when a field is cleared", () => {
    useCdBurnListStore.getState().setDiscCdText({ discTitle: "Old" });
    render(<CdBurnTextDialog open onClose={() => {}} />);
    fireEvent.change(screen.getByLabelText("Disc title"), {
      target: { value: "" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(useCdBurnListStore.getState().discTitle).toBeNull();
  });

  it("leaves the list alone on Cancel", () => {
    render(<CdBurnTextDialog open onClose={() => {}} />);
    fireEvent.change(screen.getByLabelText("Disc title"), {
      target: { value: "Not saved" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(useCdBurnListStore.getState().discTitle).toBeNull();
  });
});
