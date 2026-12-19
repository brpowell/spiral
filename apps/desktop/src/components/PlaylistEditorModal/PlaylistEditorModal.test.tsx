import { act, fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { PlaylistId } from "@/types/playlist";
import { usePlaylistStore } from "@/store/usePlaylistStore";
import { useNavigationStore } from "@/store/useNavigationStore";
import { PlaylistEditorModal } from "./PlaylistEditorModal";

describe("PlaylistEditorModal creating a playlist", () => {
  const createPlaylist = vi.fn();
  const updatePlaylist = vi.fn();

  beforeEach(() => {
    createPlaylist.mockReset().mockResolvedValue("p1" as PlaylistId);
    updatePlaylist.mockReset().mockResolvedValue(undefined);
    useNavigationStore.setState({ openPlaylist: vi.fn() });
    usePlaylistStore.setState({
      playlists: [],
      editingPlaylistId: "new",
      createPlaylist,
      updatePlaylist,
    });
  });

  it("creates a design playlist once, with its final cover", async () => {
    render(<PlaylistEditorModal />);
    fireEvent.change(document.querySelector("input.text-input")!, {
      target: { value: "Road Trip" },
    });
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "Save" }));
    });

    expect(createPlaylist).toHaveBeenCalledTimes(1);
    const [, , image] = createPlaylist.mock.calls[0];
    expect(image.imageMode).toBe("design");
    expect(image.coverBackground).toBeTruthy();
    expect(image.coverIcon).toBeTruthy();
    expect(updatePlaylist).not.toHaveBeenCalled();
  });
});
