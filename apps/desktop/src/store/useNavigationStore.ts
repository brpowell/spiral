import { create } from "zustand";
import type { ArtistBrowseMode } from "@/lib/artists/artists";
import {
  loadArtistBrowseMode,
  saveArtistBrowseMode,
} from "@/lib/artists/artistBrowsePreferences";
import {
  captureReturnContext,
  stateAfterCloseAlbum,
  stateAfterCloseArtist,
  stateAfterCloseCd,
  stateAfterClosePlaylist,
  type DetailReturnContext,
} from "@/lib/ui/navigationReturn";
import { usePlaylistStore } from "./usePlaylistStore";
import type { PlaylistId } from "@/types/playlist";

export type NavView = "albums" | "library" | "artists" | "genres";

interface NavigationState {
  view: NavView;
  albumKey: string | null;
  artistKey: string | null;
  genreKey: string | null;
  genreTitle: string | null;
  artistBrowseMode: ArtistBrowseMode;
  playlistId: PlaylistId | null;
  cdDriveId: string | null;
  /** A paired device's page, opened from the sidebar. */
  deviceId: string | null;
  /** The page of the CD being burned, or just burned. */
  cdBurnOpen: boolean;
  albumReturnContext: DetailReturnContext | null;
  artistReturnContext: DetailReturnContext | null;
  playlistReturnContext: DetailReturnContext | null;
  cdReturnContext: DetailReturnContext | null;
  setView: (view: NavView) => void;
  setArtistBrowseMode: (mode: ArtistBrowseMode) => void;
  openAlbum: (key: string) => void;
  closeAlbum: () => void;
  openArtist: (key: string) => void;
  closeArtist: () => void;
  openGenre: (key: string, title: string) => void;
  closeGenre: () => void;
  openPlaylist: (id: PlaylistId) => void;
  closePlaylist: () => void;
  openCdDrive: (id: string) => void;
  closeCdDrive: () => void;
  openDevice: (id: string) => void;
  closeDevice: () => void;
  openCdBurn: () => void;
}

function playlistsForCapture() {
  return usePlaylistStore.getState().playlists;
}

export const useNavigationStore = create<NavigationState>((set) => ({
  view: "library",
  albumKey: null,
  artistKey: null,
  genreKey: null,
  genreTitle: null,
  artistBrowseMode: loadArtistBrowseMode(),
  playlistId: null,
  cdDriveId: null,
  deviceId: null,
  cdBurnOpen: false,
  albumReturnContext: null,
  artistReturnContext: null,
  playlistReturnContext: null,
  cdReturnContext: null,

  setView: (view) =>
    set({
      view,
      albumKey: null,
      artistKey: null,
      genreKey: null,
      genreTitle: null,
      playlistId: null,
      cdDriveId: null,
      deviceId: null,
      cdBurnOpen: false,
      albumReturnContext: null,
      artistReturnContext: null,
      playlistReturnContext: null,
      cdReturnContext: null,
    }),

  setArtistBrowseMode: (artistBrowseMode) => {
    saveArtistBrowseMode(artistBrowseMode);
    set({ artistBrowseMode });
  },

  openAlbum: (albumKey) =>
    set((state) => ({
      albumKey,
      playlistId: null,
      artistKey: null,
      genreKey: null,
      genreTitle: null,
      cdDriveId: null,
      deviceId: null,
      cdBurnOpen: false,
      albumReturnContext: captureReturnContext(state, playlistsForCapture()),
    })),

  closeAlbum: () =>
    set((state) => ({
      ...stateAfterCloseAlbum(state.albumReturnContext),
      // Consume this hop so Artist→Album→Artist cannot re-enter via a stale
      // albumReturnContext that still points at the artist.
      albumReturnContext: null,
    })),

  openArtist: (artistKey) =>
    set((state) => ({
      artistKey,
      albumKey: null,
      genreKey: null,
      genreTitle: null,
      playlistId: null,
      cdDriveId: null,
      deviceId: null,
      cdBurnOpen: false,
      artistReturnContext: captureReturnContext(state, playlistsForCapture()),
    })),

  closeArtist: () =>
    set((state) => ({
      ...stateAfterCloseArtist(state.artistReturnContext),
      // Consume this hop so Album→Artist→Album cannot re-enter via a stale
      // artistReturnContext that still points at the album.
      artistReturnContext: null,
    })),

  openGenre: (genreKey, genreTitle) =>
    set({
      genreKey,
      genreTitle,
      albumKey: null,
      artistKey: null,
      playlistId: null,
      cdDriveId: null,
      deviceId: null,
      cdBurnOpen: false,
      albumReturnContext: null,
      artistReturnContext: null,
    }),

  closeGenre: () => set({ genreKey: null, genreTitle: null }),

  openPlaylist: (playlistId) =>
    set((state) => ({
      playlistId,
      albumKey: null,
      artistKey: null,
      genreKey: null,
      genreTitle: null,
      cdDriveId: null,
      deviceId: null,
      cdBurnOpen: false,
      albumReturnContext: null,
      artistReturnContext: null,
      playlistReturnContext: { kind: "sidebar", view: state.view },
    })),

  closePlaylist: () =>
    set((state) => stateAfterClosePlaylist(state.playlistReturnContext)),

  openCdDrive: (cdDriveId) =>
    set((state) => ({
      cdDriveId,
      deviceId: null,
      cdBurnOpen: false,
      albumKey: null,
      artistKey: null,
      genreKey: null,
      genreTitle: null,
      playlistId: null,
      cdReturnContext: { kind: "sidebar", view: state.view },
    })),

  closeCdDrive: () => set((state) => stateAfterCloseCd(state.cdReturnContext)),

  openDevice: (deviceId) =>
    set({
      deviceId,
      cdBurnOpen: false,
      albumKey: null,
      artistKey: null,
      genreKey: null,
      genreTitle: null,
      playlistId: null,
      cdDriveId: null,
      albumReturnContext: null,
      artistReturnContext: null,
      playlistReturnContext: null,
      cdReturnContext: null,
    }),

  // Only the sidebar opens it, so closing goes back to the sidebar view.
  closeDevice: () => set({ deviceId: null }),

  // Not the drive's page: the drive comes and goes while it burns.
  openCdBurn: () =>
    set({
      cdBurnOpen: true,
      deviceId: null,
      albumKey: null,
      artistKey: null,
      genreKey: null,
      genreTitle: null,
      playlistId: null,
      cdDriveId: null,
      albumReturnContext: null,
      artistReturnContext: null,
      playlistReturnContext: null,
      cdReturnContext: null,
    }),
}));
