import { useCallback, useMemo } from "react";
import {
  ContextMenu,
  ContextMenuItem,
  ContextMenuSeparator,
} from "@/components/ContextMenu/ContextMenu";
import {
  IconAddToQueue,
  IconDelete,
  IconDisc2,
  IconPencil,
  IconPlaylistAdd,
} from "@/components/icons";
import { t } from "@/lib/i18n/i18n";
import { playlistBurnSource } from "@/lib/cd/burnList";
import { resolvePlaylistTracks } from "@/lib/playlists/playlists";
import { useCdBurningAvailable } from "@/store/useCdBurningAvailableStore";
import { useCdBurnListStore } from "@/store/useCdBurnListStore";
import { usePlayerStore } from "@/store/usePlayerStore";
import { usePlaylistStore } from "@/store/usePlaylistStore";
import type { Playlist } from "@/types/playlist";
import { useContextMenu } from "./useContextMenu";
import { useDeletePlaylistDialog } from "./useDeletePlaylistDialog";

export function usePlaylistSidebarMenu(playlist: Playlist) {
  const library = usePlayerStore((s) => s.library);
  const addToQueue = usePlayerStore((s) => s.addToQueue);
  const openPlaylistEditor = usePlaylistStore((s) => s.openPlaylistEditor);
  const cdBurningAvailable = useCdBurningAvailable();
  const addGroupToCd = useCdBurnListStore((s) => s.addGroup);
  const { requestDelete, deleteDialog } = useDeletePlaylistDialog(playlist);

  const tracks = useMemo(
    () => resolvePlaylistTracks(playlist, library),
    [playlist, library],
  );
  const trackIds = useMemo(() => tracks.map((t) => t.id), [tracks]);

  const { onContextMenu, closeMenu, open, anchor, position, menuRef } =
    useContextMenu({
      layoutDeps: [trackIds.length, cdBurningAvailable],
    });

  const openEditor = useCallback(() => {
    closeMenu();
    openPlaylistEditor(playlist.id);
  }, [closeMenu, openPlaylistEditor, playlist.id]);

  const openDelete = useCallback(() => {
    closeMenu();
    requestDelete();
  }, [closeMenu, requestDelete]);

  const contextMenu = (
    <ContextMenu
      open={open}
      anchor={anchor}
      position={position}
      menuRef={menuRef}
    >
      <ContextMenuItem
        icon={<IconPencil />}
        label={t("common:edit")}
        onClick={openEditor}
      />
      {trackIds.length > 0 ? (
        <ContextMenuItem
          icon={<IconAddToQueue />}
          label={t("library:actions.addToQueue")}
          onClick={() => {
            closeMenu();
            addToQueue(trackIds);
          }}
        />
      ) : null}
      {cdBurningAvailable && trackIds.length > 0 ? (
        <ContextMenuItem
          icon={<IconDisc2 />}
          label={t("library:actions.addToCd")}
          onClick={() => {
            closeMenu();
            addGroupToCd(playlistBurnSource(playlist, tracks));
          }}
        />
      ) : null}
      <ContextMenuSeparator />
      <ContextMenuItem
        icon={<IconPlaylistAdd />}
        label={t("library:actions.newPlaylist")}
        onClick={() => {
          closeMenu();
          openPlaylistEditor("new");
        }}
      />
      <ContextMenuSeparator />
      <ContextMenuItem
        icon={<IconDelete />}
        label={t("common:delete")}
        className="context-menu__danger"
        onClick={openDelete}
      />
    </ContextMenu>
  );

  return { onContextMenu, contextMenu, deleteDialog };
}
