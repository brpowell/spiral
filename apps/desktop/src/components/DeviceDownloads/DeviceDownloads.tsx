import { useCallback, useMemo, useState, type RefObject } from "react";
import { useTranslation } from "react-i18next";
import { TrackList } from "@/components/TrackList/TrackList";
import {
  compareTracks,
  nextSort,
  type SortState,
} from "@/components/TrackList/trackListSort";
import type {
  TrackListSortField,
  TrackTransferState,
} from "@/components/TrackList/types";
import type { DeviceDownloadsState } from "@/hooks/useDeviceDownloads";
import { usePopularity } from "@/hooks/usePopularity";
import { isOnDevice, isWaiting } from "@/lib/devices/downloads";
import { POPULARITY_COLUMN_PROFILE } from "@/lib/popularity/profiles";
import { confirmAndApplyTrackRatings } from "@/lib/tracks/applyTrackRating";
import type { CanonicalRating } from "@/lib/tracks/trackRating";
import { useDeviceDownloading } from "@/store/useConnectedDevicesStore";
import { usePlayerStore } from "@/store/usePlayerStore";
import type { PairedDevice } from "@/types/libraryHost";
import type { Track, TrackId } from "@/types/track";
import "./DeviceDownloads.css";

/**
 * The downloads part of a device's page: the library tracks on the device or
 * on their way to it, in the standard track list. One on its way is greyed
 * out until the device reports it.
 *
 * `scrollRef` is the page's scroll container, which the list virtualizes in.
 */
export function DeviceDownloads({
  device,
  downloads,
  scrollRef,
}: {
  device: PairedDevice;
  downloads: DeviceDownloadsState;
  scrollRef: RefObject<HTMLElement | null>;
}) {
  const { t } = useTranslation("library");
  const { loaded, error } = downloads;
  const [sort, setSort] = useState<SortState>(null);

  const library = usePlayerStore((s) => s.library);
  const currentTrackId = usePlayerStore((s) => s.currentTrackId);
  const playbackState = usePlayerStore((s) => s.playbackState);
  const selectedTrackIds = usePlayerStore((s) => s.selectedTrackIds);
  const selectTracksInList = usePlayerStore((s) => s.selectTracksInList);
  const playTracks = usePlayerStore((s) => s.playTracks);
  const updateTrackInLibrary = usePlayerStore((s) => s.updateTrackInLibrary);

  const libraryById = useMemo(
    () => new Map(library.map((track) => [track.id, track])),
    [library],
  );

  // Library tracks only: one deleted from the library is on its way off.
  const listed = useMemo(
    () =>
      loaded?.rows.flatMap((row) => {
        const track =
          isOnDevice(row.status) || isWaiting(row.status)
            ? libraryById.get(row.id)
            : undefined;
        return track ? [track] : [];
      }) ?? [],
    [loaded, libraryById],
  );

  const downloading = useDeviceDownloading(device.id);
  const transferStates = useMemo(
    () =>
      new Map<TrackId, TrackTransferState>(
        loaded?.rows
          .filter((row) => isWaiting(row.status))
          .map((row) => [
            row.id,
            downloading.has(row.id) ? "downloading" : "waiting",
          ]),
      ),
    [loaded, downloading],
  );

  const { scores: popularityScores } = usePopularity(
    POPULARITY_COLUMN_PROFILE,
    { enabled: sort?.field === "popularity" },
  );

  const tracks = useMemo(
    () =>
      sort
        ? [...listed].sort((a, b) =>
            compareTracks(a, b, sort.field, sort.dir, popularityScores),
          )
        : listed,
    [listed, sort, popularityScores],
  );
  const trackIds = useMemo(() => tracks.map((track) => track.id), [tracks]);

  const handleSelectTrack = useCallback(
    (track: Track, e: React.MouseEvent) =>
      selectTracksInList(track.id, trackIds, {
        shiftKey: e.shiftKey,
        metaKey: e.metaKey || e.ctrlKey,
      }),
    [selectTracksInList, trackIds],
  );

  const handlePlayTrack = useCallback(
    (track: Track) => void playTracks(trackIds, track.id),
    [playTracks, trackIds],
  );

  const handleRatingChange = useCallback(
    (trackId: TrackId, rating: CanonicalRating) => {
      const track = libraryById.get(trackId);
      if (!track) return;
      void confirmAndApplyTrackRatings([track], rating, updateTrackInLibrary);
    },
    [libraryById, updateTrackInLibrary],
  );

  return (
    <section className="device-downloads">
      {error ? (
        <p className="device-downloads__error" role="alert">
          {error}
        </p>
      ) : null}

      {loaded ? (
        <div className="detail-view__tracks">
          <TrackList
            presetId="device"
            fillHeight={false}
            pageScrollRef={scrollRef}
            showAlbumArt
            tracks={tracks}
            transferStates={transferStates}
            selectedTrackIds={selectedTrackIds}
            currentTrackId={currentTrackId}
            playbackState={playbackState}
            onSelectTrack={handleSelectTrack}
            onPlayTrack={handlePlayTrack}
            onRatingChange={handleRatingChange}
            sortField={sort?.field}
            sortDir={sort?.dir}
            onSort={(field: TrackListSortField) =>
              setSort((current) => nextSort(current, field))
            }
            emptyMessage={t("library:device.downloads.empty", {
              name: device.name,
            })}
          />
        </div>
      ) : null}
    </section>
  );
}
