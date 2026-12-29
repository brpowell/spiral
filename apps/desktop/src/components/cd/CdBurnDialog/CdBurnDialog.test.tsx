import { act, fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { useCdBurnListStore } from "@/store/useCdBurnListStore";
import { usePlayerStore } from "@/store/usePlayerStore";
import type { Track } from "@/types/track";
import { CdBurnDialog } from "./CdBurnDialog";

function track(id: string, change: Partial<Track> = {}): Track {
  return {
    id,
    title: `Song ${id}`,
    artist: "Artist",
    album: "Album",
    albumArtist: "Band",
    durationSeconds: 60,
    filePath: `/music/${id}.flac`,
    ...change,
  } as Track;
}

beforeEach(() => {
  usePlayerStore.setState({
    library: [
      track("1"),
      track("2"),
      track("3", { album: "Mixtape Vol. 2", artist: "Mixmaster" }),
    ],
  });
  const store = useCdBurnListStore.getState();
  store.clear();
  store.addGroup({
    kind: "album",
    title: "Album",
    performer: "Band",
    tracks: [track("1"), track("2")],
  });
});

function renderDialog(onBurn = vi.fn(), onClose = vi.fn()) {
  render(<CdBurnDialog open onClose={onClose} onBurn={onBurn} />);
  return { onBurn, onClose };
}

describe("CdBurnDialog", () => {
  it("starts from the first group's album and artist, and warns about sleep", () => {
    renderDialog();
    expect(
      screen.getByRole("heading", { name: "Burn CD" }),
    ).toBeInTheDocument();
    expect(screen.getByLabelText("Disc title")).toHaveValue("Album");
    expect(screen.getByLabelText("Disc artist")).toHaveValue("Band");
    expect(screen.getByRole("alert")).toHaveTextContent(/sleep/);
  });

  it("burns with what was typed, saved to the burn list only", () => {
    const { onBurn, onClose } = renderDialog();
    fireEvent.change(screen.getByLabelText("Disc title"), {
      target: { value: "My Mix" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Burn" }));

    const state = useCdBurnListStore.getState();
    expect(state.discTitle).toBe("My Mix");
    expect(state.discPerformer).toBeNull();
    expect(state.groups[0].tracks[0].title).toBe("Song 1");
    expect(onBurn).toHaveBeenCalled();
    expect(onClose).toHaveBeenCalled();
  });

  it("goes back to the default when a field is cleared", () => {
    useCdBurnListStore.getState().setDiscCdText({ discTitle: "Old" });
    renderDialog();
    fireEvent.change(screen.getByLabelText("Disc title"), {
      target: { value: "" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Burn" }));
    expect(useCdBurnListStore.getState().discTitle).toBeNull();
  });

  it.each([
    ["Disc title", "Mix", "Mixtape Vol. 2"],
    ["Disc artist", "Mixm", "Mixmaster"],
  ])("suggests from the library in %s", (field, typed, suggestion) => {
    renderDialog();
    const input = screen.getByLabelText(field);
    act(() => input.focus());
    fireEvent.change(input, { target: { value: typed } });
    expect(
      screen.getByRole("option", { name: suggestion }),
    ).toBeInTheDocument();
  });

  it("keeps the list as it was on Cancel, and doesn't burn", () => {
    const { onBurn, onClose } = renderDialog();
    fireEvent.change(screen.getByLabelText("Disc title"), {
      target: { value: "Not saved" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(onClose).toHaveBeenCalled();
    expect(onBurn).not.toHaveBeenCalled();
    expect(useCdBurnListStore.getState().discTitle).toBeNull();
  });

  it("can't burn while burning isn't possible", () => {
    render(
      <CdBurnDialog open onClose={() => {}} onBurn={() => {}} burnDisabled />,
    );
    expect(screen.getByRole("button", { name: "Burn" })).toBeDisabled();
  });
});
