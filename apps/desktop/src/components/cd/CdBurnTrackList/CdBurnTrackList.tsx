import {
  useCallback,
  useMemo,
  type KeyboardEvent,
  type ReactNode,
  type RefObject,
} from "react";
import {
  ContextMenu,
  ContextMenuItem,
} from "@/components/ContextMenu/ContextMenu";
import { IconRemoveFromPlaylist } from "@/components/icons";
import { TrackList } from "@/components/TrackList/TrackList";
import { useContextMenu } from "@/hooks/useContextMenu";
import { useTagGroupKeys } from "@/hooks/useTagGroupKeys";
import {
  burnDropTargetFromOrder,
  burnListRows,
  burnRowProgress,
  movedBurnEntryId,
  type BurnGroup,
} from "@/lib/cd/burnList";
import { burnTitleNotes } from "@/lib/cd/cdBurnText";
import { t } from "@/lib/i18n/i18n";
import { tracksForContextAction } from "@/lib/tracks/trackSelection";
import { useCdBurnListStore } from "@/store/useCdBurnListStore";
import { useCdBurnListLocked } from "@/store/useCdBurnStore";
import { usePlayerStore } from "@/store/usePlayerStore";
import type { CdBurnState, CdBurnTextChange } from "@/types/cdBurn";
import type { Track } from "@/types/track";

const noAlbumLinks = () => false;

/** The entries a row action covers: the selection when the row is in it. */
function entriesForAction(entryId: string): string[] {
  const rowIds = new Set(
    useCdBurnListStore
      .getState()
      .groups.flatMap((group) => group.tracks.map((track) => track.entryId)),
  );
  return tracksForContextAction(
    entryId,
    usePlayerStore.getState().selectedTrackIds,
    rowIds,
  );
}

/** Right-click on a burn list row: take it, or the selection, off the CD. */
function CdBurnRowMenu({
  track,
  className = "",
  children,
}: {
  track: Track;
  className?: string;
  children: ReactNode;
}) {
  const selectedTrackIds = usePlayerStore((s) => s.selectedTrackIds);
  const selectTracksInList = usePlayerStore((s) => s.selectTracksInList);
  const removeTracks = useCdBurnListStore((s) => s.removeTracks);
  const count = selectedTrackIds.includes(track.id)
    ? selectedTrackIds.length
    : 1;
  const { onContextMenu, closeMenu, open, anchor, position, menuRef } =
    useContextMenu({
      layoutDeps: [count],
      onBeforeOpen: () => {
        if (!selectedTrackIds.includes(track.id)) {
          selectTracksInList(track.id, [track.id], {
            shiftKey: false,
            metaKey: false,
          });
        }
      },
    });

  return (
    <div
      className={`track-row-menu ${className}`.trim()}
      onContextMenu={onContextMenu}
    >
      {children}
      {open ? (
        <ContextMenu
          open={open}
          anchor={anchor}
          position={position}
          menuRef={menuRef}
        >
          <ContextMenuItem
            icon={<IconRemoveFromPlaylist />}
            label={t("library:cd.burn.removeFromCd", { count })}
            onClick={() => {
              closeMenu();
              removeTracks(entriesForAction(track.id));
            }}
          />
        </ContextMenu>
      ) : null}
    </div>
  );
}

/** While the list burns: no menu, since nothing can change. */
function CdBurnRowWithoutMenu({
  className = "",
  children,
}: {
  track: Track;
  className?: string;
  children: ReactNode;
}) {
  return <div className={`track-row-menu ${className}`.trim()}>{children}</div>;
}

interface CdBurnTrackListProps {
  pageScrollRef?: RefObject<HTMLElement | null>;
  /** Names that can't go on the disc as they are; their tracks get a mark. */
  textChanges?: CdBurnTextChange[];
  /**
   * The burn of this list, running or done: the list can't be changed then,
   * and its rows show how far the burn got.
   */
  burn?: CdBurnState | null;
  /** What was burned, once the list itself may be empty again. */
  burnedGroups?: BurnGroup[];
}

const NO_CHANGES: CdBurnTextChange[] = [];

/**
 * The burn list in the app's track list: numbered as on the disc, dragged to
 * reorder like a playlist, removed with Delete or the row menu.
 */
export function CdBurnTrackList({
  pageScrollRef,
  textChanges = NO_CHANGES,
  burn = null,
  burnedGroups,
}: CdBurnTrackListProps) {
  const listGroups = useCdBurnListStore((s) => s.groups);
  const groups = burnedGroups ?? listGroups;
  const moveTrack = useCdBurnListStore((s) => s.moveTrack);
  const removeTracks = useCdBurnListStore((s) => s.removeTracks);
  // It may be burning in another drive than the one on this page.
  const locked = useCdBurnListLocked() || burn != null;
  const selectedTrackIds = usePlayerStore((s) => s.selectedTrackIds);
  const selectTracksInList = usePlayerStore((s) => s.selectTracksInList);
  const playTracks = usePlayerStore((s) => s.playTracks);

  const rows = useMemo(() => burnListRows(groups), [groups]);
  const rowIds = useMemo(() => rows.map((row) => row.id), [rows]);
  // The burn knows what really went on the disc.
  const shownChanges = burn?.textChanges ?? textChanges;
  const titleNotes = useMemo(
    () => burnTitleNotes(shownChanges, rows),
    [shownChanges, rows],
  );
  const progress = useMemo(
    () => (burn ? burnRowProgress(burn, rowIds) : null),
    [burn, rowIds],
  );
  // The rows aren't library tracks: Rust keys their tags, as for a CD's.
  const groupKeys = useTagGroupKeys(rows);

  const handleReorder = useCallback(
    (next: string[]) => {
      const entryId = movedBurnEntryId(rowIds, next);
      if (entryId == null) return;
      const target = burnDropTargetFromOrder(groups, next, entryId);
      if (target) moveTrack(entryId, target);
    },
    [groups, moveTrack, rowIds],
  );

  const handleSelectTrack = useCallback(
    (track: Track, e: React.MouseEvent) => {
      selectTracksInList(track.id, rowIds, {
        shiftKey: e.shiftKey,
        metaKey: e.metaKey || e.ctrlKey,
      });
    },
    [rowIds, selectTracksInList],
  );

  // Plays the library tracks behind the list, in burn order.
  const handlePlayTrack = useCallback(
    (track: Track) => {
      const libraryIds = new Set(
        usePlayerStore.getState().library.map((entry) => entry.id),
      );
      const entries = groups.flatMap((group) => group.tracks);
      const start = entries.find((entry) => entry.entryId === track.id);
      if (!start || !libraryIds.has(start.trackId)) return;
      const ids = entries
        .map((entry) => entry.trackId)
        .filter((id) => libraryIds.has(id));
      void playTracks(ids, start.trackId);
    },
    [groups, playTracks],
  );

  const handleKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (locked) return;
    if (event.key !== "Delete" && event.key !== "Backspace") return;
    const row = (event.target as HTMLElement).closest(".track-list__row");
    if (!row) return;
    const index = Number(
      row
        .closest("[data-track-list-index]")
        ?.getAttribute("data-track-list-index"),
    );
    const focused = rows[index]?.id;
    if (focused == null) return;
    event.preventDefault();
    removeTracks(entriesForAction(focused));
  };

  if (rows.length === 0) {
    return <p className="detail-view__empty">{t("library:cd.burn.empty")}</p>;
  }

  return (
    <div className="cd-burn-track-list" onKeyDown={handleKeyDown}>
      <TrackList
        presetId="cd"
        tracks={rows}
        selectedTrackIds={selectedTrackIds}
        currentTrackId={null}
        playbackState="stopped"
        onSelectTrack={handleSelectTrack}
        onPlayTrack={handlePlayTrack}
        reorderable={!locked}
        onReorderTracks={handleReorder}
        rowMenu={locked ? CdBurnRowWithoutMenu : CdBurnRowMenu}
        cdImportingTrackIds={progress?.pendingIds}
        cdImportingActiveTrackId={progress?.activeId}
        cdImportCompletedTrackIds={progress?.writtenIds}
        titleNotes={titleNotes}
        canNavigateAlbum={noAlbumLinks}
        groupKeys={groupKeys}
        fillHeight={false}
        pageScrollRef={pageScrollRef}
      />
    </div>
  );
}
