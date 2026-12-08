import { create } from "zustand";
import { refreshArtDisplay } from "@/lib/art/artDisplayCache";
import { designCoverForSave } from "@/lib/playlists/designCoverImage";
import {
  addTracksToPlaylist as addTracksToPlaylistApi,
  removeTracksFromPlaylist as removeTracksFromPlaylistApi,
  reorderPlaylistTracks as reorderPlaylistTracksApi,
  reorderPlaylists as reorderPlaylistsApi,
  createPlaylist as createPlaylistApi,
  deletePlaylist as deletePlaylistApi,
  getPlaylists,
  touchPlaylist as touchPlaylistApi,
  updatePlaylist as updatePlaylistApi,
} from "@/lib/tauri";
import type { Playlist, PlaylistId } from "@/types/playlist";
import type { PlaylistImageUpdate } from "@/lib/tauri";
import type { TrackId, TrackListId } from "@/types/track";

export type PlaylistEditorTarget = PlaylistId | "new" | null;

interface PlaylistState {
  playlists: Playlist[];
  editingPlaylistId: PlaylistEditorTarget;
  pendingTrackIdsForNewPlaylist: TrackId[];

  loadPlaylists: () => Promise<void>;
  openPlaylistEditor: (
    target: PlaylistId | "new",
    pendingTrackIds?: TrackListId[],
  ) => void;
  closePlaylistEditor: () => void;
  createPlaylist: (
    title: string,
    description: string | null,
    image: PlaylistImageUpdate,
  ) => Promise<PlaylistId>;
  updatePlaylist: (
    id: PlaylistId,
    title: string,
    description: string | null,
    image: PlaylistImageUpdate,
  ) => Promise<void>;
  addTracksToPlaylist: (
    playlistId: PlaylistId,
    trackIds: TrackId[],
  ) => Promise<void>;
  removeTracksFromPlaylist: (
    playlistId: PlaylistId,
    trackIds: TrackId[],
  ) => Promise<void>;
  reorderPlaylistTracks: (
    playlistId: PlaylistId,
    trackIds: TrackId[],
  ) => Promise<void>;
  reorderPlaylists: (playlistIds: PlaylistId[]) => Promise<void>;
  touchPlaylist: (id: PlaylistId) => Promise<void>;
  deletePlaylist: (id: PlaylistId) => Promise<void>;
}

export const usePlaylistStore = create<PlaylistState>((set, get) => ({
  playlists: [],
  editingPlaylistId: null,
  pendingTrackIdsForNewPlaylist: [],

  loadPlaylists: async () => {
    const playlists = await getPlaylists();
    set({ playlists });
  },

  openPlaylistEditor: (target, pendingTrackIds) => {
    set({
      editingPlaylistId: target,
      pendingTrackIdsForNewPlaylist: pendingTrackIds ?? [],
    });
  },

  closePlaylistEditor: () => {
    set({
      editingPlaylistId: null,
      pendingTrackIdsForNewPlaylist: [],
    });
  },

  createPlaylist: async (title, description, image) => {
    const designCover = await designCoverForSave(image.imageMode, image);
    const id = await createPlaylistApi(title, description, image, designCover);
    const { pendingTrackIdsForNewPlaylist } = get();
    if (pendingTrackIdsForNewPlaylist.length > 0) {
      await addTracksToPlaylistApi(id, pendingTrackIdsForNewPlaylist);
    }
    await get().loadPlaylists();
    set({ pendingTrackIdsForNewPlaylist: [] });
    return id;
  },

  updatePlaylist: async (id, title, description, image) => {
    const previousPath =
      get().playlists.find((p) => p.id === id)?.customImagePath ?? null;
    const designCover = await designCoverForSave(image.imageMode, image);
    await updatePlaylistApi(id, title, description, image, designCover);
    await get().loadPlaylists();
    const nextPath =
      get().playlists.find((p) => p.id === id)?.customImagePath ?? null;
    // Same-path rebakes (and path renames) need a cache-bust so sidebar /
    // detail / identity art pick up the new file bytes.
    refreshArtDisplay([previousPath, nextPath, image.customImagePath]);
  },

  addTracksToPlaylist: async (playlistId, trackIds) => {
    await addTracksToPlaylistApi(playlistId, trackIds);
    await get().loadPlaylists();
  },

  removeTracksFromPlaylist: async (playlistId, trackIds) => {
    await removeTracksFromPlaylistApi(playlistId, trackIds);
    await get().loadPlaylists();
  },

  reorderPlaylistTracks: async (playlistId, trackIds) => {
    set((state) => ({
      playlists: state.playlists.map((p) =>
        p.id === playlistId ? { ...p, trackIds } : p,
      ),
    }));
    await reorderPlaylistTracksApi(playlistId, trackIds);
    await get().loadPlaylists();
  },

  reorderPlaylists: async (playlistIds) => {
    set((state) => {
      const byId = new Map(state.playlists.map((p) => [p.id, p]));
      const playlists = playlistIds
        .map((id) => byId.get(id))
        .filter((p): p is Playlist => p != null);
      return { playlists };
    });
    await reorderPlaylistsApi(playlistIds);
    await get().loadPlaylists();
  },

  touchPlaylist: async (id) => {
    await touchPlaylistApi(id);
    await get().loadPlaylists();
  },

  deletePlaylist: async (id) => {
    const previousPath =
      get().playlists.find((p) => p.id === id)?.customImagePath ?? null;
    await deletePlaylistApi(id);
    const { editingPlaylistId } = get();
    await get().loadPlaylists();
    refreshArtDisplay([previousPath]);
    if (editingPlaylistId === id) {
      set({ editingPlaylistId: null });
    }
  },
}));
