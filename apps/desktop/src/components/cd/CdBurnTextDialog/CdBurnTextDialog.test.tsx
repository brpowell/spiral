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
    expect(
      screen.getByRole("heading", { name: "Edit CD" }),
    ).toBeInTheDocument();
    expect(screen.queryByLabelText(/of track/)).not.toBeInTheDocument();
  });

  it("saves edits to the burn list only, and only what changed", () => {
    const onClose = vi.fn();
    render(<CdBurnTextDialog open onClose={onClose} />);
    fireEvent.change(screen.getByLabelText("Disc title"), {
      target: { value: "My Mix" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));

    const state = useCdBurnListStore.getState();
    expect(state.discTitle).toBe("My Mix");
    expect(state.discPerformer).toBeNull();
    expect(state.groups[0].tracks[0].title).toBe("Song 1");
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

  it("asks before throwing away edits on Cancel", () => {
    const onClose = vi.fn();
    render(<CdBurnTextDialog open onClose={onClose} />);
    fireEvent.change(screen.getByLabelText("Disc title"), {
      target: { value: "Not saved" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(onClose).not.toHaveBeenCalled();
    expect(
      screen.getByText("Unsaved edits to this CD will be lost."),
    ).toBeInTheDocument();
    expect(useCdBurnListStore.getState().discTitle).toBeNull();
  });

  it("can't save before anything changes", () => {
    render(<CdBurnTextDialog open onClose={() => {}} />);
    expect(screen.getByRole("button", { name: "Save" })).toBeDisabled();
  });
});
