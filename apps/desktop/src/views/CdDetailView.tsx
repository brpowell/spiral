import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { CdBurnButton } from "@/components/cd/CdBurnButton/CdBurnButton";
import { CdBurnAlerts } from "@/components/cd/CdBurnAlerts/CdBurnAlerts";
import { CdBurnStorageBar } from "@/components/cd/CdBurnStorageBar/CdBurnStorageBar";
import { CdBurnTrackList } from "@/components/cd/CdBurnTrackList/CdBurnTrackList";
import { CdRender } from "@/components/cd/CdRender/CdRender";
import { DetailArtistLink } from "@/components/DetailArtistLink/DetailArtistLink";
import { EntityArt } from "@/components/EntityArt/EntityArt";
import { Alert } from "@/components/common/Alert/Alert";
import { Button } from "@/components/common/Button/Button";
import {
  ContextMenuItem,
  ContextMenuSeparator,
} from "@/components/ContextMenu/ContextMenu";
import { MenuButton } from "@/components/MenuButton/MenuButton";
import { TrackList } from "@/components/TrackList/TrackList";
import {
  IconAddToQueue,
  IconBack,
  IconCheck,
  IconEject,
  IconImport,
  IconListX,
  IconPencil,
  IconPlay,
  IconRefresh,
  IconWarning,
} from "@/components/icons";
import {
  discMetadataOverrideHasEdits,
  mergeDiscDisplayLayers,
} from "@/lib/cd/cdMetadata";
import { ensureCdHeroArtValid } from "@/lib/cd/cdArt";
import {
  burnLayout,
  burnListFits,
  burnListProblem,
  burnTrackCount,
  CD_SECTORS_PER_SECOND,
} from "@/lib/cd/burnList";
import {
  discFreeSeconds,
  isAudioDisc,
  isBlankDisc,
} from "@/lib/cd/cdDiscState";
import {
  startCdHeroArtFetch,
  startCdMetadataFetch,
} from "@/lib/cd/cdMetadataFetch";
import {
  albumTotalDurationSecondsFromCd,
  cdSidebarDiscLabel,
  cdTrackListId,
  cdTrackNumberFromListId,
  cdTracksForList,
} from "@/lib/cd/cdTracks";
import { t } from "@/lib/i18n/i18n";
import { startCdImport } from "@/lib/cd/cdImport";
import { burnAttentionText } from "@/lib/cd/cdBurnText";
import { formatDurationNatural, formatTime } from "@/lib/format/format";
import { setCdDetailDrive } from "@/lib/tauri";
import {
  isAlbumInLibrary,
  linkableArtistKey,
} from "@/lib/tracks/trackNavigation";
import { useCdBurnerCheck } from "@/hooks/useCdBurnerCheck";
import { useCdBurnTextChanges } from "@/hooks/useCdBurnTextChanges";
import { useTagGroupKeys } from "@/hooks/useTagGroupKeys";
import {
  setAllTracksChecked,
  toggleTrackChecked,
} from "@/lib/tracks/trackCheckSelection";
import {
  isBurnActive,
  useCdBurnListLocked,
  useCdBurnStore,
} from "@/store/useCdBurnStore";
import { useCdBurnListStore } from "@/store/useCdBurnListStore";
import { getCdDriveById, useCdStore } from "@/store/useCdStore";
import { useCdImportBlockingPlayback } from "@/hooks/useCdImportBlockingPlayback";
import {
  useCdImportStore,
  cdImportRowIndicators,
} from "@/store/useCdImportStore";
import { useBackgroundTasksStore } from "@/store/useBackgroundTasksStore";
import { useDetailReturnLabel } from "@/hooks/useDetailReturnLabel";
import { useNavigationStore } from "@/store/useNavigationStore";
import { usePlayerStore } from "@/store/usePlayerStore";
import type { Album } from "@/types/album";
import type { Artist } from "@/types/artist";
import type { CdDisc } from "@/types/cd";
import type { CdBurnerCheck } from "@/types/cdBurn";
import type { Track, TrackListId } from "@/types/track";
import { AlertConfirmation } from "@/components/common/AlertConfirmation/AlertConfirmation";
import "./CdDetailView.css";
import "./DetailViewShared.css";

interface CdDetailViewProps {
  driveId: string;
  albums: Album[];
  artists: Artist[];
}

export function CdDetailView({ driveId, albums, artists }: CdDetailViewProps) {
  // The page scrolls; the track list virtualizes its rows in it.
  const scrollRef = useRef<HTMLDivElement>(null);
  const closeCdDrive = useNavigationStore((s) => s.closeCdDrive);
  const cdReturnContext = useNavigationStore((s) => s.cdReturnContext);
  const artistBrowseMode = useNavigationStore((s) => s.artistBrowseMode);
  const drives = useCdStore((s) => s.drives);
  const discsByDriveId = useCdStore((s) => s.discsByDriveId);
  const metadataByDriveId = useCdStore((s) => s.metadataByDriveId);
  const overridesByDriveId = useCdStore((s) => s.overridesByDriveId);
  const heroArtByDriveId = useCdStore((s) => s.heroArtByDriveId);
  const loadingDriveIds = useCdStore((s) => s.loadingDriveIds);
  const cdtextLoadingDriveIds = useCdStore((s) => s.cdtextLoadingDriveIds);
  const ejectingDriveIds = useCdStore((s) => s.ejectingDriveIds);
  const loadDisc = useCdStore((s) => s.loadDisc);
  const ejectDrive = useCdStore((s) => s.ejectDrive);
  const openCdAlbumEditor = useCdStore((s) => s.openCdAlbumEditor);
  const clearDiscOverride = useCdStore((s) => s.clearDiscOverride);

  const playCdTracks = usePlayerStore((s) => s.playCdTracks);
  const addCdToQueue = usePlayerStore((s) => s.addCdToQueue);
  const selectedTrackIds = usePlayerStore((s) => s.selectedTrackIds);
  const selectTracksInList = usePlayerStore((s) => s.selectTracksInList);
  const storeCdDriveId = usePlayerStore((s) => s.cdDriveId);
  const storeCurrentTrackId = usePlayerStore((s) => s.currentTrackId);
  const playbackState = usePlayerStore((s) => s.playbackState);
  const cdImportBlockingPlayback = useCdImportBlockingPlayback(driveId);
  const isFetchingMetadata = useBackgroundTasksStore((s) =>
    s.tasks.some(
      (task) =>
        task.key === `cd-metadata-${driveId}` && task.status === "running",
    ),
  );
  const cdImportProgress = useCdImportStore((s) =>
    s.progress?.driveId === driveId ? s.progress : null,
  );
  const cdImportCompletedDisplay = useCdImportStore(
    (s) => s.completedDisplayByDriveId[driveId],
  );
  const clearCdImportCompletedDisplay = useCdImportStore(
    (s) => s.clearCompletedDisplay,
  );

  useEffect(() => {
    return () => {
      clearCdImportCompletedDisplay(driveId);
    };
  }, [driveId, clearCdImportCompletedDisplay]);

  const {
    importingTrackIds: cdImportingTrackIds,
    activeTrackId: cdImportingActiveTrackId,
    completedTrackIds: cdImportCompletedTrackIds,
  } = useMemo(
    () =>
      cdImportRowIndicators(
        cdImportProgress,
        cdImportCompletedDisplay,
        cdTrackListId,
      ),
    [cdImportProgress, cdImportCompletedDisplay],
  );

  const burnGroups = useCdBurnListStore((s) => s.groups);
  const burnListTrackCount = burnTrackCount(burnGroups);
  const [clearBurnListOpen, setClearBurnListOpen] = useState(false);
  const clearBurnList = useCdBurnListStore((s) => s.clear);
  const burnListLocked = useCdBurnListLocked();

  // A burn that finished while this page was open stays on it until the user
  // leaves, instead of making way for the disc it made.
  const completed = useCdBurnStore((s) =>
    s.completed?.burn.driveId === driveId ? s.completed : null,
  );
  const clearCompletedBurn = useCdBurnStore((s) => s.clearCompleted);
  useEffect(
    () => () => clearCompletedBurn(driveId),
    [driveId, clearCompletedBurn],
  );

  const [checkedTrackIds, setCheckedTrackIds] = useState<TrackListId[]>([]);
  const [refetchOverrideConfirmOpen, setRefetchOverrideConfirmOpen] =
    useState(false);

  const drive = getCdDriveById(drives, driveId);
  const rawDisc = discsByDriveId[driveId];
  const remoteMetadata = metadataByDriveId[driveId] ?? null;
  const discOverride = overridesByDriveId[driveId];
  const discIdentity = rawDisc == null ? null : (rawDisc.discId ?? "unknown");
  const lastDiscIdentityRef = useRef<string | null>(discIdentity);
  useEffect(() => {
    // A different disc (or none) in this drive: drop the previous disc's
    // import checkmarks so they don't carry over to the new one.
    if (lastDiscIdentityRef.current === discIdentity) return;
    lastDiscIdentityRef.current = discIdentity;
    if (useCdImportStore.getState().progress?.driveId === driveId) return;
    clearCdImportCompletedDisplay(driveId);
  }, [discIdentity, driveId, clearCdImportCompletedDisplay]);
  const burn = useCdBurnStore((s) =>
    isBurnActive(s.burn) && s.burn?.driveId === driveId ? s.burn : null,
  );
  const isBurningHere = burn != null;
  // The disc as it was before it was burned, for the page of its burn: the
  // drive can't read it meanwhile, and pushes it out after some test burns.
  const [lastBlank, setLastBlank] = useState<{
    disc: CdDisc;
    check: CdBurnerCheck | null;
  } | null>(null);
  const disc = useMemo(() => {
    if (completed || (isBurningHere && !isBlankDisc(rawDisc))) {
      return (
        lastBlank?.disc ?? { driveId, state: "blank" as const, tracks: [] }
      );
    }
    if (rawDisc == null) return rawDisc;
    return mergeDiscDisplayLayers(rawDisc, remoteMetadata, discOverride);
  }, [
    completed,
    isBurningHere,
    lastBlank,
    driveId,
    rawDisc,
    remoteMetadata,
    discOverride,
  ]);
  const { check: currentCheck, error: burnerError } = useCdBurnerCheck(
    driveId,
    // Not while it burns: the drive is busy, and would only answer with an error.
    !completed && !isBurningHere && isBlankDisc(rawDisc)
      ? (rawDisc ?? null)
      : null,
  );
  // Meanwhile, what it said before still holds.
  const latestCheck =
    isBurningHere && lastBlank?.disc === rawDisc
      ? (lastBlank?.check ?? null)
      : currentCheck;
  if (
    !completed &&
    rawDisc &&
    isBlankDisc(rawDisc) &&
    (lastBlank?.disc !== rawDisc || lastBlank.check !== latestCheck)
  ) {
    setLastBlank({ disc: rawDisc, check: latestCheck });
  }
  const burnerCheck =
    completed || isBurningHere
      ? (currentCheck ?? lastBlank?.check ?? null)
      : currentCheck;
  const writeCapabilities = burnerCheck
    ? {
        sessionAtOnce: burnerCheck.mode !== "trackAtOnce",
        cdText: burnerCheck.mode === "gaplessWithCdText",
      }
    : disc?.writeCapabilities;
  const burnTotalSeconds = useMemo(
    () =>
      burnLayout(completed?.groups ?? burnGroups, {
        gapless: burnerCheck?.mode !== "trackAtOnce",
      }).totalSeconds,
    [completed, burnGroups, burnerCheck?.mode],
  );
  const burnTextChanges = useCdBurnTextChanges(
    burnerCheck?.mode === "gaplessWithCdText",
  );
  // What the page shows of it, running or just finished.
  const shownBurn = burn ?? completed?.burn ?? null;
  const burnProblem = completed ? burnAttentionText(completed.burn) : null;
  const isLoading = loadingDriveIds.has(driveId) || disc === undefined;
  const isLoadingCdText = cdtextLoadingDriveIds.has(driveId);
  const heroArtPath =
    discOverride?.artPath?.trim() || heroArtByDriveId[driveId] || null;
  const isEjecting = ejectingDriveIds.has(driveId);
  const showBack =
    cdReturnContext != null && cdReturnContext.kind !== "sidebar";
  const backLabel = useDetailReturnLabel(cdReturnContext, artists);
  const isActiveCdPlayback = storeCdDriveId === driveId;
  const currentTrackId = isActiveCdPlayback ? storeCurrentTrackId : null;
  const activePlaybackState = isActiveCdPlayback ? playbackState : "stopped";

  const libraryAlbumKeys = useMemo(
    () => new Set(albums.map((album) => album.key)),
    [albums],
  );
  const libraryArtistKeys = useMemo(
    () => new Set(artists.map((artist) => artist.key)),
    [artists],
  );

  useEffect(() => {
    void loadDisc(driveId);
  }, [driveId, loadDisc]);

  useEffect(() => {
    void (async () => {
      const valid = await ensureCdHeroArtValid(driveId);
      if (!valid) {
        startCdHeroArtFetch(driveId);
      }
    })();
  }, [driveId]);

  useEffect(() => {
    void setCdDetailDrive(driveId);
    return () => {
      void setCdDetailDrive(null);
    };
  }, [driveId]);

  const tracks = useMemo(() => (disc ? cdTracksForList(disc) : []), [disc]);
  // The disc's tracks aren't library tracks: Rust keys their tags.
  const cdGroupKeys = useTagGroupKeys(tracks);

  const canNavigateAlbum = useCallback(
    (track: Track) =>
      isAlbumInLibrary(cdGroupKeys.get(track.id), libraryAlbumKeys),
    [cdGroupKeys, libraryAlbumKeys],
  );

  const heroArtistKey = useMemo(
    () =>
      linkableArtistKey(
        tracks[0] && cdGroupKeys.get(tracks[0].id),
        libraryArtistKeys,
        artistBrowseMode,
      ),
    [tracks, cdGroupKeys, libraryArtistKeys, artistBrowseMode],
  );

  const trackIds = useMemo(() => tracks.map((track) => track.id), [tracks]);
  const trackIdsKey = trackIds.join(",");

  useEffect(() => {
    setCheckedTrackIds(trackIds);
  }, [driveId, trackIdsKey, trackIds]);

  const handlePlayDisc = useCallback(() => {
    if (!disc || disc.tracks.length === 0) return;
    void playCdTracks(driveId, tracks, disc.tracks[0].number);
  }, [disc, driveId, playCdTracks, tracks]);

  const handleAddToQueue = useCallback(() => {
    if (tracks.length === 0) return;
    addCdToQueue(driveId, tracks);
  }, [addCdToQueue, driveId, tracks]);

  const handlePlayTrack = useCallback(
    (track: Track) => {
      void playCdTracks(driveId, tracks, cdTrackNumberFromListId(track.id));
    },
    [driveId, playCdTracks, tracks],
  );

  const handleSelectTrack = useCallback(
    (track: Track, e: React.MouseEvent) => {
      selectTracksInList(track.id, trackIds, {
        shiftKey: e.shiftKey,
        metaKey: e.metaKey || e.ctrlKey,
      });
    },
    [selectTracksInList, trackIds],
  );

  const handleToggleChecked = useCallback(
    (track: Track, checked: boolean) => {
      setCheckedTrackIds((current) =>
        toggleTrackChecked(track.id, trackIds, current, checked),
      );
    },
    [trackIds],
  );

  const handleToggleAllChecked = useCallback(
    (checked: boolean) => {
      setCheckedTrackIds(setAllTracksChecked(trackIds, checked));
    },
    [trackIds],
  );

  const handleStartImport = useCallback(() => {
    if (!disc || checkedTrackIds.length === 0) return;
    startCdImport({
      driveId,
      disc,
      year: disc.year ?? remoteMetadata?.year ?? null,
      checkedTrackNumbers: checkedTrackIds.map(cdTrackNumberFromListId),
    });
  }, [checkedTrackIds, disc, driveId, remoteMetadata?.year]);

  const handleRefetchMetadata = useCallback(() => {
    if (discMetadataOverrideHasEdits(discOverride)) {
      setRefetchOverrideConfirmOpen(true);
      return;
    }
    startCdMetadataFetch(driveId);
  }, [discOverride, driveId]);

  const handleConfirmRefetchOverrides = useCallback(async () => {
    await clearDiscOverride(driveId);
    startCdMetadataFetch(driveId);
  }, [clearDiscOverride, driveId]);

  // The drive can drop out in the middle of a burn.
  if (!drive && !shownBurn) {
    return null;
  }

  const title = completed?.burn.discTitle || cdSidebarDiscLabel(disc);
  const isBlank = isBlankDisc(disc);
  // Nothing to play and no room to burn: data, or a burn that didn't finish.
  // A disc being burned can read like that too.
  const isUnusable =
    disc != null && !isBlank && !isAudioDisc(disc) && burn == null;
  const showBurnList = isBlank;
  const artistLine =
    disc && !isBlank ? disc.artist?.trim() || t("common:unknownArtist") : null;
  const freeSeconds = disc && isBlank ? discFreeSeconds(disc) : null;
  const blankStats = isBlank
    ? [
        disc?.rewritable ? t("library:cd.blank.rewritable") : null,
        // With burning on, the disc space bar says this.
        freeSeconds != null && !showBurnList
          ? t("library:cd.blank.freeTime", {
              time: formatDurationNatural(freeSeconds),
            })
          : null,
      ].filter(Boolean)
    : [];
  // The drive's own answer can differ from what the system read; believe the
  // smaller, since the burn is refused if it doesn't fit.
  const freeSectors =
    isBlank && disc?.freeSectors
      ? Math.min(disc.freeSectors, burnerCheck?.capacitySectors ?? Infinity)
      : (burnerCheck?.capacitySectors ?? null);
  const burnFits = burnListFits(burnTotalSeconds, freeSectors);
  const burnFreeSeconds =
    isBlank && freeSectors != null && freeSectors > 0
      ? freeSectors / CD_SECTORS_PER_SECOND
      : null;
  const listProblem = burnListProblem(burnGroups);
  const canBurn =
    !completed &&
    isBlank &&
    burnFits &&
    burnListTrackCount > 0 &&
    listProblem == null;
  const totalDuration = disc ? albumTotalDurationSecondsFromCd(disc.tracks) : 0;
  const hasTracks = disc != null && disc.tracks.length > 0;
  const checkedCount = checkedTrackIds.length;
  const allTracksChecked =
    disc != null && checkedCount > 0 && checkedCount === disc.tracks.length;
  const importLabel = allTracksChecked
    ? t("library:cd.import.toLibrary")
    : t("library:cd.import.tracks", { count: checkedCount });

  const heroArt = (
    <EntityArt
      artPath={heroArtPath}
      alt={title}
      className="album-art--hero cd-detail__art"
    />
  );

  return (
    <div className="cd-detail detail-view">
      <div className="detail-view__body" ref={scrollRef}>
        <div className="detail-view__chrome">
          {showBack ? (
            <div className="cd-detail__toolbar">
              <Button
                variant="ghost"
                size="sm"
                className="cd-detail__back"
                onClick={closeCdDrive}
              >
                <IconBack />
                {backLabel}
              </Button>
            </div>
          ) : null}

          <section className="cd-detail__hero">
            {isBlank || burn ? (
              <CdRender
                burn={shownBurn}
                capacitySectors={freeSectors}
                rewritable={disc?.rewritable === true}
                className="cd-detail__art cd-detail__disc"
                fallback={heroArt}
              />
            ) : (
              heroArt
            )}
            <div className="cd-detail__meta">
              <h1 className="cd-detail__title">{title}</h1>
              {artistLine ? (
                <DetailArtistLink
                  className="cd-detail__artist"
                  name={artistLine}
                  artistKey={heroArtistKey}
                />
              ) : null}
              {hasTracks ? (
                <p className="cd-detail__stats">
                  {[
                    disc.year != null ? String(disc.year) : null,
                    t("library:counts.tracks", { count: disc.tracks.length }),
                    formatTime(totalDuration),
                  ]
                    .filter(Boolean)
                    .join(" · ")}
                </p>
              ) : null}
              {blankStats.length > 0 ? (
                <p className="cd-detail__stats">{blankStats.join(" · ")}</p>
              ) : null}
              {showBurnList ? (
                <div className="cd-detail__storage">
                  {burnFreeSeconds != null ? (
                    <CdBurnStorageBar
                      usedSeconds={burnTotalSeconds}
                      freeSeconds={burnFreeSeconds}
                    />
                  ) : null}
                </div>
              ) : null}
              <div className="detail-view__actions">
                {showBurnList || burn ? (
                  <CdBurnButton
                    driveId={driveId}
                    check={completed ? null : burnerCheck}
                    canBurn={canBurn}
                  />
                ) : null}
                {hasTracks && !showBurnList ? (
                  <>
                    <Button
                      variant="secondary"
                      size="sm"
                      disabled={cdImportBlockingPlayback}
                      onClick={handlePlayDisc}
                    >
                      <IconPlay />
                      {t("library:actions.playAll")}
                    </Button>
                    <Button
                      variant="secondary"
                      size="sm"
                      disabled={checkedCount === 0 || cdImportBlockingPlayback}
                      onClick={handleStartImport}
                    >
                      <IconImport />
                      {importLabel}
                    </Button>
                  </>
                ) : null}
                {isUnusable ? (
                  <Button
                    variant="secondary"
                    size="sm"
                    disabled={isEjecting}
                    onClick={() => void ejectDrive(driveId)}
                  >
                    <IconEject />
                    {isEjecting
                      ? t("library:cd.actions.ejecting")
                      : t("library:cd.actions.eject")}
                  </Button>
                ) : (
                  <MenuButton
                    ariaLabel={t("library:cd.actions.ariaLabel")}
                    triggerPlacement="below-start"
                    layoutDeps={[
                      tracks.length,
                      isEjecting,
                      isBurningHere,
                      isFetchingMetadata,
                      remoteMetadata != null,
                      cdImportBlockingPlayback,
                      showBurnList,
                      burnListTrackCount,
                      burnListLocked,
                    ]}
                    size="sm"
                    variant="secondary"
                  >
                    {(close) => {
                      const eject = (
                        <ContextMenuItem
                          icon={<IconEject />}
                          label={
                            isEjecting
                              ? t("library:cd.actions.ejecting")
                              : t("library:cd.actions.eject")
                          }
                          disabled={isEjecting || isBurningHere}
                          onClick={() => {
                            close();
                            void ejectDrive(driveId);
                          }}
                        />
                      );

                      if (showBurnList || burn) {
                        return (
                          <>
                            {eject}
                            <ContextMenuSeparator />
                            <ContextMenuItem
                              icon={<IconListX />}
                              label={t("library:cd.burn.clearAll")}
                              className="context-menu__danger"
                              disabled={
                                burnListLocked || burnListTrackCount === 0
                              }
                              onClick={() => {
                                close();
                                setClearBurnListOpen(true);
                              }}
                            />
                          </>
                        );
                      }

                      return (
                        <>
                          <ContextMenuItem
                            icon={<IconPencil />}
                            label={t("library:cd.editor.editAlbum")}
                            disabled={
                              disc == null || isBlank || isLoading || isEjecting
                            }
                            onClick={() => {
                              close();
                              openCdAlbumEditor(driveId);
                            }}
                          />
                          <ContextMenuItem
                            icon={<IconRefresh />}
                            label={
                              isFetchingMetadata
                                ? t("library:cd.actions.fetchingMetadata")
                                : remoteMetadata != null
                                  ? t("library:cd.actions.refetchMetadata")
                                  : t("library:cd.actions.fetchMetadata")
                            }
                            disabled={
                              disc == null ||
                              isBlank ||
                              isLoading ||
                              isEjecting ||
                              isFetchingMetadata
                            }
                            onClick={() => {
                              close();
                              handleRefetchMetadata();
                            }}
                          />
                          {hasTracks ? (
                            <>
                              <ContextMenuSeparator />
                              <ContextMenuItem
                                icon={<IconAddToQueue />}
                                label={t("library:cd.actions.addToQueue")}
                                disabled={cdImportBlockingPlayback}
                                onClick={() => {
                                  close();
                                  handleAddToQueue();
                                }}
                              />
                            </>
                          ) : null}
                          <ContextMenuSeparator />
                          {eject}
                        </>
                      );
                    }}
                  </MenuButton>
                )}
              </div>
              {isUnusable ? (
                <Alert
                  variant="warning"
                  icon={<IconWarning />}
                  className="cd-detail__alert"
                >
                  {t("library:cd.status.notAudioCd")}
                </Alert>
              ) : null}
              {completed ? (
                <Alert
                  variant={burnProblem == null ? "success" : "warning"}
                  icon={burnProblem == null ? <IconCheck /> : <IconWarning />}
                  className="cd-detail__alert"
                >
                  {burnProblem == null
                    ? t("library:cd.burn.finished")
                    : t("library:cd.burn.finishedUnsure", {
                        problem: burnProblem,
                      })}
                </Alert>
              ) : showBurnList ? (
                <CdBurnAlerts
                  usedSeconds={burnTotalSeconds}
                  freeSeconds={burnFreeSeconds}
                  writeCapabilities={writeCapabilities}
                  listProblem={listProblem}
                  driveError={burnerError}
                />
              ) : null}
            </div>
          </section>
        </div>

        <div className="detail-view__tracks">
          {shownBurn ? (
            <CdBurnTrackList
              pageScrollRef={scrollRef}
              burn={shownBurn}
              burnedGroups={completed?.groups}
            />
          ) : isLoading ? (
            <p className="detail-view__status">
              {t("library:cd.status.readingDisc")}
            </p>
          ) : disc == null ? (
            <p className="detail-view__status">
              {t("library:cd.status.noAudioCd")}
            </p>
          ) : showBurnList ? (
            <CdBurnTrackList
              pageScrollRef={scrollRef}
              textChanges={burnTextChanges}
            />
          ) : isBlank ? (
            <p className="detail-view__status">
              {t("library:cd.blank.message")}
            </p>
          ) : isUnusable ? null : disc.tracks.length === 0 ? (
            <p className="detail-view__status">
              {t("library:cd.status.couldNotReadTracks")}
            </p>
          ) : (
            <>
              {isLoadingCdText ? (
                <p className="cd-detail__status cd-detail__status--secondary">
                  {t("library:cd.status.readingTrackTitles")}
                </p>
              ) : null}
              <TrackList
                presetId="cd"
                fillHeight={false}
                pageScrollRef={scrollRef}
                tracks={tracks}
                selectedTrackIds={selectedTrackIds}
                currentTrackId={currentTrackId}
                playbackState={activePlaybackState}
                onSelectTrack={handleSelectTrack}
                onPlayTrack={handlePlayTrack}
                canNavigateAlbum={canNavigateAlbum}
                groupKeys={cdGroupKeys}
                cdDriveId={driveId}
                checkMode
                checkedTrackIds={checkedTrackIds}
                onToggleChecked={handleToggleChecked}
                onToggleAllChecked={handleToggleAllChecked}
                cdImportingTrackIds={cdImportingTrackIds}
                cdImportingActiveTrackId={cdImportingActiveTrackId}
                cdImportCompletedTrackIds={cdImportCompletedTrackIds}
                readOnly
                emptyMessage={t("library:cd.status.emptyDisc")}
              />
            </>
          )}
        </div>
      </div>

      <AlertConfirmation
        open={clearBurnListOpen}
        onClose={() => setClearBurnListOpen(false)}
        title={t("library:cd.burn.clearConfirm.title")}
        confirmLabel={t("library:cd.burn.clearConfirm.confirm")}
        onConfirm={clearBurnList}
      >
        {t("library:cd.burn.clearConfirm.body", { count: burnListTrackCount })}
      </AlertConfirmation>

      <AlertConfirmation
        open={refetchOverrideConfirmOpen}
        onClose={() => setRefetchOverrideConfirmOpen(false)}
        title={t("library:cd.refetchOverrideConfirm.title")}
        confirmLabel={t("library:cd.refetchOverrideConfirm.confirm")}
        onConfirm={handleConfirmRefetchOverrides}
      >
        {t("library:cd.refetchOverrideConfirm.body")}
      </AlertConfirmation>
    </div>
  );
}
