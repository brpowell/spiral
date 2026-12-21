import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  albumTotalDurationSeconds,
  groupAlbumTracksByDisc,
} from "@/lib/albums/albums";
import { albumBurnSource } from "@/lib/cd/burnList";
import { openConvertForTrackIds } from "@/lib/files/convertTracks";
import { isTrackConvertible } from "@/lib/import/pendingImportTrack";
import { confirmAndApplyTrackRatings } from "@/lib/tracks/applyTrackRating";
import { formatDurationNatural } from "@/lib/format/format";
import { linkableArtistKey } from "@/lib/tracks/trackNavigation";
import {
  useLibraryGroupingSettled,
  useLibraryGroups,
} from "@/store/useLibraryGroupingStore";
import type { CanonicalRating } from "@/lib/tracks/trackRating";
import { DetailArtistLink } from "@/components/DetailArtistLink/DetailArtistLink";
import { EntityArt } from "@/components/EntityArt/EntityArt";
import { AddToPlaylistSubmenu } from "@/components/AddToPlaylistSubmenu/AddToPlaylistSubmenu";
import { Button } from "@/components/common/Button/Button";
import {
  ContextMenuItem,
  ContextMenuSeparator,
} from "@/components/ContextMenu/ContextMenu";
import { MenuButton } from "@/components/MenuButton/MenuButton";
import { TrackList } from "@/components/TrackList/TrackList";
import {
  compareTracks,
  nextSort,
  type SortState,
} from "@/components/TrackList/trackListSort";
import type { TrackListSortField } from "@/components/TrackList/types";
import { usePopularity } from "@/hooks/usePopularity";
import { POPULARITY_COLUMN_PROFILE } from "@/lib/popularity/profiles";
import {
  IconAddToQueue,
  IconBack,
  IconConvert,
  IconDelete,
  IconDisc,
  IconDisc2,
  IconPencil,
  IconPlay,
} from "@/components/icons";
import { useRemoveTracksDialog } from "@/hooks/useRemoveTracksDialog";
import { useDetailReturnLabel } from "@/hooks/useDetailReturnLabel";
import { useCdBurningAvailable } from "@/store/useCdBurningAvailableStore";
import { useCdBurnListStore } from "@/store/useCdBurnListStore";
import { useNavigationStore } from "@/store/useNavigationStore";
import { usePlayerStore } from "@/store/usePlayerStore";
import type { Album } from "@/types/album";
import type { Artist } from "@/types/artist";
import type { Track, TrackId } from "@/types/track";
import "./AlbumDetailView.css";
import "./DetailViewShared.css";

/** What the list shows while no other column is chosen: disc, then track number. */
const DEFAULT_SORT = { field: "trackNumber", dir: "asc" } as const;

interface AlbumDetailViewProps {
  albums: Album[];
  artists: Artist[];
  albumKey: string;
}

export function AlbumDetailView({
  albums,
  artists,
  albumKey,
}: AlbumDetailViewProps) {
  const { t } = useTranslation("library");
  // The page scrolls; the track lists virtualize their rows in it.
  const scrollRef = useRef<HTMLDivElement>(null);
  const closeAlbum = useNavigationStore((s) => s.closeAlbum);
  const albumReturnContext = useNavigationStore((s) => s.albumReturnContext);
  const artistBrowseMode = useNavigationStore((s) => s.artistBrowseMode);
  const playTracks = usePlayerStore((s) => s.playTracks);
  const currentTrackId = usePlayerStore((s) => s.currentTrackId);
  const playbackState = usePlayerStore((s) => s.playbackState);
  const selectedTrackIds = usePlayerStore((s) => s.selectedTrackIds);
  const selectTracksInList = usePlayerStore((s) => s.selectTracksInList);
  const openAlbumEditor = usePlayerStore((s) => s.openAlbumEditor);
  const addToQueue = usePlayerStore((s) => s.addToQueue);
  const updateTrackInLibrary = usePlayerStore((s) => s.updateTrackInLibrary);
  const cdBurningAvailable = useCdBurningAvailable();
  const addGroupToCd = useCdBurnListStore((s) => s.addGroup);

  const playlistSubmenuRef = useRef<HTMLDivElement>(null);
  const album = albums.find((a) => a.key === albumKey);
  const { trackKeys } = useLibraryGroups();
  const groupingSettled = useLibraryGroupingSettled();
  const { openRemoveDialog, removeDialog } = useRemoveTracksDialog(
    album?.tracks ?? [],
  );
  const backLabel = useDetailReturnLabel(albumReturnContext, artists);
  const libraryArtistKeys = useMemo(
    () => new Set(artists.map((artist) => artist.key)),
    [artists],
  );
  const albumArtistKey = useMemo(
    () =>
      linkableArtistKey(
        album?.tracks[0] && trackKeys.get(album.tracks[0].id),
        libraryArtistKeys,
        artistBrowseMode,
      ),
    [album, libraryArtistKeys, artistBrowseMode, trackKeys],
  );
  const discGroups = useMemo(
    () => (album ? groupAlbumTracksByDisc(album.tracks) : []),
    [album],
  );
  // null means the album's natural order (by disc, then track number).
  const [sort, setSort] = useState<SortState>(null);
  const { scores: popularityScores } = usePopularity(
    POPULARITY_COLUMN_PROFILE,
    { enabled: sort?.field === "popularity" },
  );
  // Sorting stays within each disc; the discs themselves keep their order.
  const sortedDiscGroups = useMemo(
    () =>
      sort
        ? discGroups.map((group) => ({
            ...group,
            tracks: [...group.tracks].sort((x, y) =>
              compareTracks(x, y, sort.field, sort.dir, popularityScores),
            ),
          }))
        : discGroups,
    [discGroups, sort, popularityScores],
  );
  const sortedTracks = useMemo(
    () => sortedDiscGroups.flatMap((group) => group.tracks),
    [sortedDiscGroups],
  );
  const multipleDiscs = discGroups.length > 1;

  const handleSort = (field: TrackListSortField) => {
    setSort((current) => {
      const next = nextSort(current ?? DEFAULT_SORT, field);
      return next && next.field === DEFAULT_SORT.field && next.dir === "asc"
        ? null
        : next;
    });
  };

  const handleRatingChange = useCallback(
    (trackId: TrackId, rating: CanonicalRating) => {
      const track = usePlayerStore
        .getState()
        .library.find((t) => t.id === trackId);
      if (!track) return;
      void confirmAndApplyTrackRatings([track], rating, updateTrackInLibrary);
    },
    [updateTrackInLibrary],
  );

  // A key the grouping doesn't have yet may be new (an album just renamed):
  // only close once the grouping has caught up with the library.
  useEffect(() => {
    if (!album && groupingSettled) {
      closeAlbum();
    }
  }, [album, groupingSettled, closeAlbum]);

  if (!album) {
    return null;
  }

  const trackIds = sortedTracks.map((t) => t.id);
  const convertibleCount = album.tracks.filter((track) =>
    isTrackConvertible(track),
  ).length;
  const totalDuration = albumTotalDurationSeconds(album.tracks);

  const handlePlayAll = () => {
    const first = sortedTracks[0];
    if (first) void playTracks(trackIds, first.id);
  };

  const handleAddToQueue = () => {
    addToQueue(trackIds);
  };

  const handleSelectTrack = (track: Track, e: React.MouseEvent) => {
    selectTracksInList(track.id, trackIds, {
      shiftKey: e.shiftKey,
      metaKey: e.metaKey || e.ctrlKey,
    });
  };

  const handlePlayTrack = (track: Track) => {
    void playTracks(trackIds, track.id);
  };

  const trackListProps = {
    presetId: "album" as const,
    pageScrollRef: scrollRef,
    selectedTrackIds,
    currentTrackId,
    playbackState,
    onSelectTrack: handleSelectTrack,
    onPlayTrack: handlePlayTrack,
    sortField: (sort ?? DEFAULT_SORT).field,
    sortDir: (sort ?? DEFAULT_SORT).dir,
    onSort: handleSort,
    onRatingChange: handleRatingChange,
  };

  return (
    <div className="album-detail detail-view">
      {removeDialog}
      <div className="detail-view__body" ref={scrollRef}>
        <div className="detail-view__chrome">
          <div className="album-detail__toolbar">
            <Button
              variant="ghost"
              size="sm"
              className="album-detail__back"
              onClick={closeAlbum}
            >
              <IconBack />
              {backLabel}
            </Button>
          </div>

          <section className="album-detail__hero">
            <EntityArt
              artPath={album.artPath}
              alt={album.title}
              className="album-art--hero album-detail__art"
            />
            <div className="album-detail__meta">
              <h1 className="album-detail__title">{album.title}</h1>
              <DetailArtistLink
                className="album-detail__artist"
                name={album.artist}
                artistKey={albumArtistKey}
              />
              <p className="album-detail__stats">
                {[
                  album.year != null ? String(album.year) : null,
                  t("counts.tracks", { count: album.tracks.length }),
                  formatDurationNatural(totalDuration),
                ]
                  .filter(Boolean)
                  .join(" · ")}
              </p>
              <div className="detail-view__actions">
                <Button
                  variant="secondary"
                  size="sm"
                  onClick={() => openAlbumEditor(album.key)}
                >
                  <IconPencil />
                  {t("actions.editAlbum")}
                </Button>
                <MenuButton
                  ariaLabel={t("views.albums.actionsAria")}
                  layoutDeps={[
                    album.tracks.length,
                    convertibleCount,
                    cdBurningAvailable,
                  ]}
                  size="sm"
                  triggerPlacement="below-start"
                  variant="secondary"
                  dismissExcludeRefs={[playlistSubmenuRef]}
                >
                  {(close) => (
                    <>
                      <ContextMenuItem
                        icon={<IconPlay />}
                        label={t("actions.playAll")}
                        disabled={album.tracks.length === 0}
                        onClick={() => {
                          close();
                          handlePlayAll();
                        }}
                      />
                      {album.tracks.length > 0 ? (
                        <ContextMenuItem
                          icon={<IconAddToQueue />}
                          label={t("actions.addToQueue")}
                          onClick={() => {
                            close();
                            handleAddToQueue();
                          }}
                        />
                      ) : null}
                      {album.tracks.length > 0 ? (
                        <ContextMenuSeparator />
                      ) : null}
                      {album.tracks.length > 0 ? (
                        <AddToPlaylistSubmenu
                          trackIds={trackIds}
                          closeMenu={close}
                          panelRef={playlistSubmenuRef}
                        />
                      ) : null}
                      {cdBurningAvailable && album.tracks.length > 0 ? (
                        <ContextMenuItem
                          icon={<IconDisc2 />}
                          label={t("actions.addToCd")}
                          onClick={() => {
                            close();
                            addGroupToCd(albumBurnSource(album));
                          }}
                        />
                      ) : null}
                      {convertibleCount > 0 ? (
                        <ContextMenuItem
                          icon={<IconConvert />}
                          label={t("actions.convertAlbum", {
                            count: convertibleCount,
                          })}
                          onClick={() => {
                            close();
                            openConvertForTrackIds(
                              album.tracks.map((track) => track.id),
                            );
                          }}
                        />
                      ) : null}
                      {album.tracks.length > 0 ? (
                        <ContextMenuSeparator />
                      ) : null}
                      {album.tracks.length > 0 ? (
                        <ContextMenuItem
                          icon={<IconDelete />}
                          label={t("actions.removeFromLibrary", {
                            count: album.tracks.length,
                          })}
                          className="context-menu__danger"
                          onClick={() => {
                            close();
                            openRemoveDialog();
                          }}
                        />
                      ) : null}
                    </>
                  )}
                </MenuButton>
              </div>
            </div>
          </section>
        </div>

        <div className="detail-view__tracks">
          {multipleDiscs ? (
            <div className="album-detail__discs">
              {sortedDiscGroups.map(({ discNumber, tracks: discTracks }) => (
                <section key={discNumber} className="album-detail__disc">
                  <h2 className="album-detail__disc-label">
                    <IconDisc aria-hidden />
                    {t("entity.disc", { number: discNumber })}
                  </h2>
                  <TrackList
                    {...trackListProps}
                    fillHeight={false}
                    tracks={discTracks}
                  />
                </section>
              ))}
            </div>
          ) : (
            <TrackList
              {...trackListProps}
              fillHeight={false}
              tracks={sortedTracks}
            />
          )}
        </div>
      </div>
    </div>
  );
}
