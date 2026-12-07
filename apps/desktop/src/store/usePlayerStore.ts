import { groupTracksIntoGenres } from "@/lib/genres/genres";
import { create } from "zustand";
import { notifyCrossfadeVisual } from "@/lib/playback/crossfadeVisualClock";
import { notifyLivePosition } from "@/lib/playback/livePosition";
import {
  pinPlaybackPosition,
  resolvePlaybackDisplaySeconds,
} from "@/lib/playback/playbackClockPin";
import * as audio from "@/lib/playback";
import { cdPlaybackTracks } from "@/lib/cd/cdPlaybackArt";
import {
  isCdTrackListId,
  cdTrackNumberFromListId,
  playableRefFromTrackListId,
  resolvePlaybackSource,
  trackListIdForPlayable,
} from "@/lib/playback";
import { buildPlaybackOrder } from "@/lib/playback/playbackOrder";
import { findPlaybackTrack } from "@/lib/playback/playbackTrack";
import { artistByKey, type ArtistBrowseMode } from "@/lib/artists/artists";
import { libraryGroups } from "./useLibraryGroupingStore";
import {
  pickAndImportLibraryPaths,
  startLibraryImport,
} from "@/lib/import/libraryImport";
import { isCdImportBlockingPlayback } from "@/lib/cd/cdImportGuard";
import {
  showQueueAddedToast,
  showQueueAddedToastForTracks,
} from "@/lib/playback/queueToast";
import { seekRatioToPositionSeconds } from "@/lib/playback/playbackSeek";
import {
  parseRepeatMode,
  prunePlaybackSession,
} from "@/lib/playback/playbackSession";
import {
  closeListen,
  closeListenForHandoff,
  openListen,
  pauseListenAccumulation,
  resumeListenAccumulation,
  type ListenCompletion,
  type ListenEventPayload,
} from "@/lib/playback/listenSession";
import { usePlaybackSettingsStore } from "./usePlaybackSettingsStore";
import { usePopularityStore } from "./usePopularityStore";
import {
  getLibrary,
  getPlaybackSession,
  recordListenEvent,
  removeTrack,
} from "@/lib/tauri";
import {
  applyTrackSelection,
  type TrackSelectionModifiers,
} from "@/lib/tracks/trackSelection";
import {
  cycleRepeatMode,
  toggleRepeatMode,
  getAutoplayNextId,
  getManualNextId,
  getManualPreviousId,
  shuffleNewTrackList,
  restoreSequentialOrder,
  shuffleTrackList,
} from "@/lib/playback/playbackQueue";
import {
  isPendingTrackId,
  isTrackImporting,
} from "@/lib/import/pendingImportTrack";
import { fileExists } from "@/lib/art/artPath";
import {
  mergeLibraryClientState,
  isMissingFileError,
  isSourceUnavailableError,
  isTrackMissingFile,
  withTrackMissingFile,
  withTrackSourceOffline,
} from "@/lib/tracks/missingFileTrack";
import { showMissingTrackSkippedToast } from "@/lib/playback/playbackToast";
import { removedFilesUnreachablePayload } from "@/lib/toast/toastPayloads";
import { useBackgroundTasksStore } from "./useBackgroundTasksStore";
import {
  errorMessageFromUnknown,
  reportCdPlaybackFailure,
} from "@/lib/cd/cdPlaybackFailure";
import { reportUnexpectedError } from "@/lib/activity/unexpectedErrorToast";
import {
  findNextPlayableInOrder,
  getNextSkippingKnownUnplayable,
  isTrackKnownUnplayable,
  type PlaybackNextIdFn,
  isSourceUnavailable,
} from "@/lib/playback/playbackSkip";
import type { PlayableRef } from "@/types/playable";
import type { PlaybackSource } from "@/lib/playback";
import type { CrossfadeVisualState } from "@/lib/playback";
import type {
  PlaybackState,
  RepeatMode,
  Track,
  TrackId,
  TrackListId,
} from "@/types/track";
import { playOrResume } from "@/lib/playback/playbackStart";

export type TrackEditorTab =
  "details" | "art" | "file" | "lyrics" | "musicbrainz";

interface PlayerState {
  library: Track[];
  /** True once the first `loadLibrary` settles, so an empty library can be told apart from one still loading. */
  libraryLoaded: boolean;
  playContextIds: TrackListId[];
  /** Set list order from before shuffle was applied, so turning shuffle off can restore it. */
  sequentialContextIds: TrackListId[] | null;
  manualQueueIds: TrackListId[];
  currentTrackId: TrackListId | null;
  currentPlayable: PlayableRef | null;
  /** When playing from a CD, the active drive and synthetic track rows. */
  cdDriveId: string | null;
  playbackTracks: Track[];
  /** CD rows added to the manual queue before playback begins. */
  cdQueueContext: { driveId: string; tracks: Track[] } | null;
  selectedTrackIds: TrackListId[];
  selectionAnchorId: TrackListId | null;
  playbackState: PlaybackState;
  positionSeconds: number;
  /** Non-null while the user is scrubbing; shared by seek bar and skin time display. */
  seekPreviewRatio: number | null;
  /** Outgoing/incoming track blend while a crossfade is underway. */
  crossfadeVisual: CrossfadeVisualState | null;
  volume: number;
  muted: boolean;
  balance: number;
  repeatMode: RepeatMode;
  shuffle: boolean;
  editingTrackIds: TrackListId[];
  trackEditorInitialTab: TrackEditorTab;
  editingAlbumKey: string | null;
  albumEditorInitialTab: "details" | "art" | "musicbrainz";
  /** When true, Album MusicBrainz tab opens the release search picker once. */
  albumEditorAutoOpenMbSearch: boolean;
  editingArtistKey: string | null;
  editingArtistBrowseMode: ArtistBrowseMode;
  editingGenreKey: string | null;
  /** Bumped when lyrics are saved so now-playing UI can refetch. */
  lyricsRevisionByTrackId: Record<TrackId, number>;

  /**
   * Replace library rows from disk. Pass `{ preservePlayback: true }` for
   * mid-session refreshes so the startup session snapshot is not applied
   * over live audio.
   */
  loadLibrary: (options?: { preservePlayback?: boolean }) => Promise<void>;
  stagePendingImportTracks: (tracks: Track[]) => void;
  applyImportTrackUpdates: (
    activations: { pendingId: TrackListId; track: Track }[],
    removedPendingIds: TrackListId[],
  ) => void;
  addToLibrary: () => Promise<void>;
  importFromPaths: (paths: string[]) => void;
  playTrack: (
    id: TrackListId,
    options?: PlaybackAdvanceOptions,
  ) => Promise<void>;
  playTracks: (ids: TrackListId[], startId: TrackListId) => Promise<void>;
  playCdTracks: (
    driveId: string,
    tracks: Track[],
    startTrackNumber: number,
  ) => Promise<void>;
  stopCdPlaybackForDrive: (driveId: string) => void;
  selectTracksInList: (
    id: TrackListId,
    orderedIds: TrackListId[],
    modifiers: TrackSelectionModifiers,
  ) => void;
  clearSelection: () => void;
  pause: () => void;
  resume: () => void;
  togglePlayPause: () => void;
  seek: (ratio: number) => void;
  beginSeekPreview: () => void;
  updateSeekPreview: (ratio: number) => void;
  commitSeekPreview: (ratio: number) => void;
  seekRelative: (deltaSeconds: number) => void;
  previousTrack: () => void;
  nextTrack: () => void;
  setVolume: (volume: number) => void;
  setBalance: (balance: number) => void;
  toggleMute: () => void;
  addToQueue: (ids: TrackListId[]) => void;
  addCdToQueue: (driveId: string, tracks: Track[]) => void;
  removeFromQueue: (id: TrackListId) => void;
  clearSetList: () => void;
  cycleRepeat: () => void;
  toggleRepeat: () => void;
  toggleShuffle: () => void;
  openTrackEditor: (
    ids: TrackListId | TrackListId[],
    options?: { tab?: TrackEditorTab },
  ) => void;
  closeTrackEditor: () => void;
  openAlbumEditor: (
    albumKey: string,
    options?: {
      tab?: "details" | "art" | "musicbrainz";
      autoOpenMbSearch?: boolean;
    },
  ) => void;
  closeAlbumEditor: () => void;
  clearAlbumEditorAutoOpenMbSearch: () => void;
  openArtistEditor: (artistKey: string, browseMode: ArtistBrowseMode) => void;
  closeArtistEditor: () => void;
  openGenreEditor: (genreKey: string) => void;
  closeGenreEditor: () => void;
  updateTrackInLibrary: (track: Track) => void;
  updateTracksInLibrary: (tracks: Track[]) => void;
  notifyTrackLyricsUpdated: (trackId: TrackId) => void;
  removeTrackFromLibrary: (
    id: TrackListId,
    deleteFromDisk: boolean,
  ) => Promise<void>;
  removeTracksFromLibrary: (
    ids: TrackListId[],
    deleteFromDisk: boolean,
  ) => Promise<void>;
}

function cdPlayContextIds(state: PlayerState): TrackListId[] {
  if (state.playContextIds.length > 0) return state.playContextIds;
  if (state.cdDriveId == null || state.playbackTracks.length === 0) {
    return state.playContextIds;
  }
  return state.playbackTracks.map((track) => track.id);
}

function getPlaybackOrder(get: () => PlayerState): TrackListId[] {
  const state = get();
  return buildPlaybackOrder(
    state.manualQueueIds,
    cdPlayContextIds(state),
    state.library,
    state.currentTrackId,
  );
}

function pruneIdsMany(
  ids: TrackListId[],
  removed: Set<TrackListId>,
): TrackListId[] {
  return ids.filter((id) => !removed.has(id));
}

function applyActiveTrackHandoff(
  set: (
    partial:
      Partial<PlayerState> | ((state: PlayerState) => Partial<PlayerState>),
  ) => void,
  get: () => PlayerState,
  incomingPlayable: PlayableRef,
  incomingTrackListId: TrackListId,
): void {
  const outgoingId = get().currentTrackId;
  if (outgoingId !== null && !isCdTrackListId(outgoingId)) {
    // Crossfade / auto handoff — close outgoing once (onEnd is suppressed).
    // Near-complete listens count as natural_end, not skipped.
    const payload = closeListenForHandoff(
      audio.getPositionSeconds(),
      audio.getDurationSeconds() || undefined,
    );
    if (payload) persistListenEvent(payload, get);
  }

  set((current) => ({
    currentPlayable: incomingPlayable,
    currentTrackId: incomingTrackListId,
    positionSeconds: audio.getPositionSeconds(),
    seekPreviewRatio: null,
    manualQueueIds: current.manualQueueIds.filter(
      (trackId) => trackId !== incomingTrackListId,
    ),
    library:
      incomingPlayable.type === "library"
        ? current.library.map((track) =>
            track.id === incomingPlayable.trackId
              ? withTrackMissingFile(track, false)
              : track,
          )
        : current.library,
    ...(incomingPlayable.type === "library"
      ? { cdDriveId: null, playbackTracks: [] }
      : {}),
  }));

  if (incomingPlayable.type === "library") {
    const track = get().library.find((t) => t.id === incomingPlayable.trackId);
    openListen(incomingPlayable.trackId, track?.durationSeconds ?? null, true);
  }
}

let positionInterval: ReturnType<typeof setTimeout> | null = null;

function stopPositionPoll(
  set?: (
    partial:
      Partial<PlayerState> | ((state: PlayerState) => Partial<PlayerState>),
  ) => void,
): void {
  if (positionInterval !== null) {
    clearTimeout(positionInterval);
    positionInterval = null;
  }
  notifyCrossfadeVisual(null);
  set?.({ crossfadeVisual: null });
}

function sameCrossfadeIdentity(
  prev: CrossfadeVisualState | null,
  next: CrossfadeVisualState | null,
): boolean {
  if (prev === next) return true;
  if (prev === null || next === null) return false;
  return (
    prev.outgoingTrackId === next.outgoingTrackId &&
    prev.incomingTrackId === next.incomingTrackId
  );
}

function crossedCrossfadeHalfway(
  prev: CrossfadeVisualState | null,
  next: CrossfadeVisualState | null,
): boolean {
  if (prev === null || next === null) return false;
  return prev.progress >= 0.5 !== next.progress >= 0.5;
}

function positionPollIntervalMs(
  get: () => PlayerState,
  positionSeconds: number,
): number {
  if (audio.isCrossfadeInProgress()) return 75;

  if (!audio.isCrossfadeControllerActive()) {
    return 500;
  }

  const state = get();
  if (state.playbackState !== "playing") return 500;

  const duration = audio.getDurationSeconds();
  if (!duration) return 500;

  const settings = usePlaybackSettingsStore.getState();
  const remaining = duration - positionSeconds;
  const nearEndHeadroom = settings.crossfadeEnabled
    ? settings.crossfadeSeconds + 1
    : audio.GAPLESS_PRELOAD_HEADROOM_SECONDS + 1;
  if (remaining <= nearEndHeadroom) return 75;
  return 500;
}

function tryScheduleCrossfade(
  set: (
    partial:
      Partial<PlayerState> | ((state: PlayerState) => Partial<PlayerState>),
  ) => void,
  get: () => PlayerState,
  positionSeconds: number,
): void {
  if (!audio.isCrossfadeControllerActive()) {
    return;
  }
  if (audio.isCrossfadeInProgress()) return;

  const state = get();
  if (state.playbackState !== "playing" || state.currentTrackId === null) {
    return;
  }
  if (!state.currentPlayable) return;

  const order = getPlaybackOrder(get);
  // This runs on every position tick, so what it passes over is only told
  // once the handoff happens.
  const skippedIds: TrackListId[] = [];
  const nextId = getNextSkippingKnownUnplayable(
    order,
    state.currentTrackId,
    state.repeatMode,
    state.library,
    getAutoplayNextId,
    (skippedId) => skippedIds.push(skippedId),
  );
  if (nextId === null) return;

  const nextPlayable = playableRefFromTrackListId(nextId, state.cdDriveId);
  if (!nextPlayable) return;

  const ctx = buildCrossfadeScheduleContext(
    get,
    set,
    nextPlayable,
    nextId,
    skippedIds,
  );
  if (!ctx) return;

  const settings = usePlaybackSettingsStore.getState();
  if (settings.crossfadeEnabled) {
    audio.maybeScheduleCrossfade({ ...ctx, positionSeconds });
  } else {
    audio.maybeScheduleGapless({ ...ctx, positionSeconds });
  }
}

function buildCrossfadeScheduleContext(
  get: () => PlayerState,
  set: (
    partial:
      Partial<PlayerState> | ((state: PlayerState) => Partial<PlayerState>),
  ) => void,
  nextPlayable: PlayableRef,
  nextTrackId: TrackListId,
  skippedIds: readonly TrackListId[] = [],
): Parameters<typeof audio.startCrossfadeNow>[0] | null {
  const settings = usePlaybackSettingsStore.getState();
  const state = get();
  const currentPlayable = state.currentPlayable;
  if (!currentPlayable) return null;

  const currentSource = resolvePlaybackSource(currentPlayable, state.library);
  const nextSource = resolvePlaybackSource(nextPlayable, state.library);
  if (!currentSource || !nextSource) return null;

  const eligible = settings.crossfadeEnabled
    ? audio.canCrossfade(currentSource, nextSource)
    : audio.canGapless(currentSource, nextSource);
  if (!eligible) return null;

  const outgoingDuration = audio.getDurationSeconds();
  if (!outgoingDuration) return null;

  return {
    crossfadeSeconds: settings.crossfadeSeconds,
    currentPlayable,
    currentTrackId: state.currentTrackId!,
    currentSource,
    nextPlayable,
    nextSource,
    nextTrackId,
    repeatMode: state.repeatMode,
    volume: state.volume,
    muted: state.muted,
    balance: state.balance,
    outgoingDuration,
    positionSeconds: audio.getPositionSeconds(),
    onActiveTrackChange: ({ incomingPlayable, incomingTrackListId }) => {
      applyActiveTrackHandoff(set, get, incomingPlayable, incomingTrackListId);
      for (const id of skippedIds) notifySkippedMissing(get, id);
    },
  };
}

function getManualAdvanceFromTrackId(
  get: () => PlayerState,
): TrackListId | null {
  const crossfadeTarget = audio.getCrossfadeIncomingTrackId();
  if (crossfadeTarget !== null) return crossfadeTarget;
  return get().currentTrackId;
}

function tryStartManualCrossfade(
  set: (
    partial:
      Partial<PlayerState> | ((state: PlayerState) => Partial<PlayerState>),
  ) => void,
  get: () => PlayerState,
  nextPlayable: PlayableRef,
  nextTrackId: TrackListId,
): boolean {
  const settings = usePlaybackSettingsStore.getState();
  if (!settings.crossfadeEnabled || !settings.crossfadeOnSkip) return false;
  if (!audio.isCrossfadeControllerActive()) return false;

  const state = get();
  if (state.playbackState !== "playing" || state.currentTrackId === null) {
    return false;
  }
  if (state.repeatMode === "one") return false;

  const ctx = buildCrossfadeScheduleContext(
    get,
    set,
    nextPlayable,
    nextTrackId,
  );
  if (!ctx) return false;

  audio.startCrossfadeNow(ctx);
  return true;
}

function stopPlaybackAtQueueEnd(
  set: (
    partial:
      Partial<PlayerState> | ((state: PlayerState) => Partial<PlayerState>),
  ) => void,
): void {
  stopPositionPoll(set);
  set({
    playbackState: "stopped",
    positionSeconds: 0,
    seekPreviewRatio: null,
    crossfadeVisual: null,
  });
}

function handleQueueEnd(
  set: (
    partial:
      Partial<PlayerState> | ((state: PlayerState) => Partial<PlayerState>),
  ) => void,
): void {
  const settings = usePlaybackSettingsStore.getState();
  if (
    settings.crossfadeEnabled &&
    audio.isCrossfadeControllerActive() &&
    !audio.isCrossfadeInProgress()
  ) {
    const duration = audio.getDurationSeconds();
    const fadeSec = audio.effectiveFadeSeconds(
      duration,
      settings.crossfadeSeconds,
    );
    audio.fadeOutAndStop(fadeSec, () => {
      stopPlaybackAtQueueEnd(set);
    });
    return;
  }

  stopPlaybackAtQueueEnd(set);
}

function startPositionPoll(
  set: (
    partial:
      Partial<PlayerState> | ((state: PlayerState) => Partial<PlayerState>),
  ) => void,
  get: () => PlayerState,
): void {
  stopPositionPoll(set);

  const tick = () => {
    const positionSeconds = resolvePlaybackDisplaySeconds(
      audio.getPositionSeconds(),
    );
    const crossfadeVisual = usePlaybackSettingsStore.getState()
      .crossfadeVisualEnabled
      ? audio.getCrossfadeVisualState()
      : null;
    notifyCrossfadeVisual(crossfadeVisual);
    notifyLivePosition(positionSeconds);
    const prevVisual = get().crossfadeVisual;
    if (
      !sameCrossfadeIdentity(prevVisual, crossfadeVisual) ||
      crossedCrossfadeHalfway(prevVisual, crossfadeVisual)
    ) {
      set({ crossfadeVisual });
    }
    tryScheduleCrossfade(set, get, positionSeconds);

    const intervalMs = positionPollIntervalMs(get, positionSeconds);
    positionInterval = setTimeout(tick, intervalMs);
  };

  positionInterval = setTimeout(
    tick,
    positionPollIntervalMs(get, get().positionSeconds),
  );
}

interface PlaybackAdvanceOptions {
  /** How to step through the set list past missing tracks. */
  getNextId?: PlaybackNextIdFn;
}

interface PlayResolvedPlayableOptions extends PlaybackAdvanceOptions {
  playContextIds?: TrackListId[];
  playbackTracks?: Track[];
  cdDriveId?: string | null;
}

/** Dual-deck handoff controller for library files and CD (crossfade or gapless). */
function shouldUseCrossfadeController(
  source: PlaybackSource,
  _state: PlayerState,
  _playable: PlayableRef,
): boolean {
  return source.kind === "file" || source.kind === "cd";
}

let playResolvedGeneration = 0;

function setLibraryTrackMissingFile(
  set: (
    partial:
      Partial<PlayerState> | ((state: PlayerState) => Partial<PlayerState>),
  ) => void,
  trackId: TrackId,
  missing: boolean,
): void {
  set((state) => ({
    library: state.library.map((track) =>
      track.id === trackId ? withTrackMissingFile(track, missing) : track,
    ),
  }));
}

/** Flag a track missing and tell the user it was skipped. */
function handlePlaybackFileMissing(
  set: (
    partial:
      Partial<PlayerState> | ((state: PlayerState) => Partial<PlayerState>),
  ) => void,
  get: () => PlayerState,
  trackId: TrackId,
): void {
  setLibraryTrackMissingFile(set, trackId, true);
  notifySkippedMissing(get, trackId);
}

/**
 * A source's folder isn't answering: flag every track in it missing, as each
 * would be found to be one by one, and tell the user `trackId` was skipped.
 */
function handleSourceUnavailable(
  set: (
    partial:
      Partial<PlayerState> | ((state: PlayerState) => Partial<PlayerState>),
  ) => void,
  get: () => PlayerState,
  sourceId: number,
  trackId: TrackId,
): void {
  set((state) => ({
    library: state.library.map((track) =>
      track.sourceId === sourceId && !isTrackImporting(track)
        ? withTrackSourceOffline(track)
        : track,
    ),
  }));
  notifySkippedMissing(get, trackId);
}

/**
 * A source's folder answers again: clear the offline flag from its tracks.
 * Their files are tested as they're played, like any other.
 */
function handleSourceAvailable(
  set: (
    partial:
      Partial<PlayerState> | ((state: PlayerState) => Partial<PlayerState>),
  ) => void,
  sourceId: number,
): void {
  set((state) => ({
    library: state.library.map((track) =>
      track.sourceId === sourceId && track.sourceOffline
        ? withTrackMissingFile(track, false)
        : track,
    ),
  }));
}

/** Skipping passes over importing tracks too, which aren't worth a mention. */
function notifySkippedMissing(get: () => PlayerState, trackId: TrackId): void {
  const track = get().library.find((item) => item.id === trackId);
  if (track && isTrackMissingFile(track)) {
    showMissingTrackSkippedToast(track);
  }
}

async function advanceToPlayableInOrder(
  set: (
    partial:
      Partial<PlayerState> | ((state: PlayerState) => Partial<PlayerState>),
  ) => void,
  get: () => PlayerState,
  fromTrackId: TrackListId,
  getNextId: PlaybackNextIdFn,
  offlineSourceIds: number[] = [],
): Promise<void> {
  const state = get();
  const order = getPlaybackOrder(get);
  const nextId = await findNextPlayableInOrder(
    order,
    fromTrackId,
    state.repeatMode,
    state.library,
    getNextId,
    {
      offlineSourceIds,
      onSkippedMissing: (trackId) => notifySkippedMissing(get, trackId),
      onDiscoveredMissing: (trackId) => {
        handlePlaybackFileMissing(set, get, trackId);
      },
      onSourceUnavailable: (sourceId, trackId) =>
        handleSourceUnavailable(set, get, sourceId, trackId),
      onSourceAvailable: (sourceId) => handleSourceAvailable(set, sourceId),
    },
  );

  if (nextId === null) {
    if (!audio.isPlaying()) {
      stopPositionPoll(set);
      set({
        playbackState: "stopped",
        positionSeconds: 0,
        seekPreviewRatio: null,
      });
    }
    return;
  }

  await playResolvedPlayable({ type: "library", trackId: nextId }, set, get, {
    getNextId,
  });
}

/**
 * A track couldn't be played: find out why and flag it. Its source folder is
 * tested first; if that's offline, every track in it is flagged offline.
 * Otherwise the file itself is tested, and flagged missing if it's gone.
 * False when both are there (the failure was something else).
 *
 * `error` is what playback reported. A folder that isn't responding (reads
 * timing out) is offline even when the folder test passes: a dropped network
 * share can keep answering that from a cache.
 */
async function flagUnplayableTrack(
  set: (
    partial:
      Partial<PlayerState> | ((state: PlayerState) => Partial<PlayerState>),
  ) => void,
  get: () => PlayerState,
  trackId: TrackId,
  options: { fileKnownMissing?: boolean; error?: unknown } = {},
): Promise<"source" | "file" | null> {
  const track = get().library.find((item) => item.id === trackId);
  if (!track) return null;
  const folderNotResponding =
    options.error !== undefined && isSourceUnavailableError(options.error);
  if (
    track.sourceId !== undefined &&
    (folderNotResponding || (await isSourceUnavailable(track.sourceId)))
  ) {
    handleSourceUnavailable(set, get, track.sourceId, trackId);
    return "source";
  }
  if (options.fileKnownMissing || !(await fileExists(track.filePath))) {
    handlePlaybackFileMissing(set, get, trackId);
    return "file";
  }
  return null;
}

async function handleMissingLibraryPlayback(
  set: (
    partial:
      Partial<PlayerState> | ((state: PlayerState) => Partial<PlayerState>),
  ) => void,
  get: () => PlayerState,
  trackId: TrackId,
  generation: number,
  options?: PlayResolvedPlayableOptions,
  error?: unknown,
): Promise<void> {
  // The folder may be what's gone (e.g. playback said it isn't responding).
  const flagged = await flagUnplayableTrack(set, get, trackId, {
    fileKnownMissing: true,
    error,
  });
  if (generation !== playResolvedGeneration) return;
  // Just found offline: trust that over a folder test in the walk, which a
  // dropped share can answer from its cache.
  const sourceId = get().library.find((item) => item.id === trackId)?.sourceId;
  await advanceToPlayableInOrder(
    set,
    get,
    trackId,
    options?.getNextId ?? getManualNextId,
    flagged === "source" && sourceId !== undefined ? [sourceId] : [],
  );
}

async function playResolvedPlayable(
  playable: PlayableRef,
  set: (
    partial:
      Partial<PlayerState> | ((state: PlayerState) => Partial<PlayerState>),
  ) => void,
  get: () => PlayerState,
  options?: PlayResolvedPlayableOptions,
): Promise<void> {
  if (playable.type === "cd" && isCdImportBlockingPlayback(playable.driveId)) {
    return;
  }

  const state = get();
  const source = resolvePlaybackSource(playable, state.library);
  if (!source) {
    reportUnexpectedError({
      kind: "libraryPlayback",
      err: "track not found",
      logMessage: "Playback failed: track not found",
      details: { reason: "source_missing" },
    });
    set({
      playbackState: "stopped",
    });
    return;
  }

  const trackListId = trackListIdForPlayable(playable);
  const generation = ++playResolvedGeneration;

  if (source.kind === "file" && playable.type === "library") {
    // Settle the track's folder first: if it isn't accessible, everything in
    // it is offline, and its file needn't be tried. If it was flagged offline
    // and answers again, its tracks are cleared and the file is tried.
    const track = state.library.find((item) => item.id === playable.trackId);
    const sourceId = track?.sourceId;
    if (sourceId !== undefined) {
      const offline = await isSourceUnavailable(sourceId);
      if (generation !== playResolvedGeneration) return;
      if (offline) {
        handleSourceUnavailable(set, get, sourceId, playable.trackId);
        await advanceToPlayableInOrder(
          set,
          get,
          playable.trackId,
          options?.getNextId ?? getManualNextId,
        );
        return;
      }
      if (track?.sourceOffline) handleSourceAvailable(set, sourceId);
    }
    const exists = await fileExists(source.path);
    if (generation !== playResolvedGeneration) return;
    if (!exists) {
      await handleMissingLibraryPlayback(
        set,
        get,
        playable.trackId,
        generation,
        options,
      );
      return;
    }
  }

  try {
    const useCrossfade = shouldUseCrossfadeController(source, state, playable);

    if (useCrossfade) {
      await audio.crossfadeLoadAndPlay(source, {
        volume: state.volume,
        muted: state.muted,
        balance: state.balance,
      });
    } else {
      await audio.loadSource(source);
      if (generation !== playResolvedGeneration) return;
      audio.setVolume(state.volume);
      audio.setMuted(state.muted);
      audio.setBalance(state.balance);
      audio.play();
    }

    if (generation !== playResolvedGeneration) return;

    if (playable.type === "library") {
      const track = get().library.find((t) => t.id === playable.trackId);
      const previous = openListen(
        playable.trackId,
        track?.durationSeconds ?? null,
        true,
      );
      if (previous) persistListenEvent(previous, get);
    } else {
      flushListenClose("skipped", get);
    }

    set((current) => ({
      currentPlayable: playable,
      currentTrackId: trackListId,
      playbackState: "playing",
      positionSeconds: 0,
      seekPreviewRatio: null,
      manualQueueIds: current.manualQueueIds.filter(
        (trackId) => trackId !== trackListId,
      ),
      library:
        playable.type === "library"
          ? current.library.map((track) =>
              track.id === playable.trackId
                ? withTrackMissingFile(track, false)
                : track,
            )
          : current.library,
      ...(options?.playContextIds !== undefined
        ? { playContextIds: options.playContextIds }
        : {}),
      ...(options?.playbackTracks !== undefined
        ? { playbackTracks: options.playbackTracks }
        : {}),
      ...(options?.cdDriveId !== undefined
        ? { cdDriveId: options.cdDriveId }
        : {}),
      ...(playable.type === "library"
        ? { cdDriveId: null, playbackTracks: [] }
        : {}),
    }));
    startPositionPoll(set, get);
  } catch (err) {
    if (generation !== playResolvedGeneration) return;
    const message = errorMessageFromUnknown(err);
    console.error("Playback failed:", err);
    if (playable.type === "library" && isMissingFileError(err)) {
      await handleMissingLibraryPlayback(
        set,
        get,
        playable.trackId,
        generation,
        options,
        err,
      );
      return;
    }
    if (playable.type === "cd") {
      reportCdPlaybackFailure({
        message,
        driveId: playable.driveId,
        trackNumber: playable.trackNumber,
      });
      set({
        playbackState: "stopped",
      });
      return;
    }
    reportUnexpectedError({
      kind: "libraryPlayback",
      err,
      logMessage: `Playback failed: ${message}`,
    });
    set({
      playbackState: "stopped",
    });
  }
}

async function primeCdTrackPaused(
  driveId: string,
  tracks: Track[],
  trackId: TrackId,
  set: (partial: Partial<PlayerState>) => void,
): Promise<void> {
  const trackNumber = cdTrackNumberFromListId(trackId);
  const playable = { type: "cd" as const, driveId, trackNumber };
  const playbackTracks = cdPlaybackTracks(driveId, tracks);
  try {
    await audio.loadSource({
      kind: "cd",
      driveId,
      trackNumber,
    });
    set({
      currentPlayable: playable,
      currentTrackId: trackId,
      cdDriveId: driveId,
      playbackTracks,
      playbackState: "paused",
      positionSeconds: 0,
      seekPreviewRatio: null,
    });
  } catch (err) {
    const message = errorMessageFromUnknown(err);
    console.error("Failed to load CD track:", err);
    reportCdPlaybackFailure({
      message,
      driveId,
      trackNumber,
    });
    set({
      playbackState: "stopped",
    });
  }
}

async function primeTrackPaused(
  id: TrackListId,
  library: Track[],
  set: (
    partial:
      Partial<PlayerState> | ((state: PlayerState) => Partial<PlayerState>),
  ) => void,
  get: () => PlayerState,
): Promise<void> {
  const track = library.find((t) => t.id === id);
  if (!track) return;

  try {
    const exists = await fileExists(track.filePath);
    if (!exists) {
      handlePlaybackFileMissing(set, get, id);
      return;
    }

    await audio.load(track.filePath);
    set({
      currentTrackId: id,
      playbackState: "paused",
      positionSeconds: 0,
      seekPreviewRatio: null,
      library: library.map((item) =>
        item.id === id ? withTrackMissingFile(item, false) : item,
      ),
    });
  } catch (err) {
    const message = err instanceof Error ? err.message : String(err);
    console.error("Failed to load track:", err);
    if (isMissingFileError(err)) {
      handlePlaybackFileMissing(set, get, id);
      return;
    }
    reportUnexpectedError({
      kind: "libraryPlayback",
      err,
      logMessage: `Playback failed: ${message}`,
    });
    set({
      playbackState: "stopped",
    });
  }
}

const PREVIOUS_DOUBLE_TAP_MS = 2_000;
let lastPreviousPressAt = 0;

function prunePlaybackIds(
  ids: TrackListId[],
  libraryIds: Set<TrackListId>,
): TrackListId[] {
  return ids.filter((id) => libraryIds.has(id));
}

function prunePendingIds(ids: TrackListId[]): TrackListId[] {
  return ids.filter((id) => !isPendingTrackId(id));
}

function interactiveLibraryIds(library: Track[]): TrackListId[] {
  return library.filter((t) => !isTrackImporting(t)).map((t) => t.id);
}

function refreshLibraryPreservingPlayback(
  library: Track[],
  set: (
    partial:
      Partial<PlayerState> | ((state: PlayerState) => Partial<PlayerState>),
  ) => void,
  get: () => PlayerState,
): void {
  const state = get();
  if (state.cdDriveId !== null) {
    set({ library: mergeLibraryClientState(state.library, library) });
    return;
  }

  const libraryIds = new Set(library.map((t) => t.id));
  const playContextIds = prunePlaybackIds(state.playContextIds, libraryIds);
  const manualQueueIds = prunePlaybackIds(state.manualQueueIds, libraryIds);
  const currentTrackId =
    state.currentTrackId !== null && libraryIds.has(state.currentTrackId)
      ? state.currentTrackId
      : null;

  if (state.currentTrackId !== null && currentTrackId === null) {
    audio.unload();
    stopPositionPoll(set);
    set({
      library: mergeLibraryClientState(state.library, library),
      playContextIds,
      manualQueueIds,
      currentTrackId: null,
      playbackState: "stopped",
      positionSeconds: 0,
      seekPreviewRatio: null,
    });
    return;
  }

  const priorTrack =
    state.currentTrackId !== null
      ? state.library.find((track) => track.id === state.currentTrackId)
      : undefined;
  const updatedTrack =
    currentTrackId !== null
      ? library.find((track) => track.id === currentTrackId)
      : undefined;
  const filePathChanged =
    priorTrack != null &&
    updatedTrack != null &&
    priorTrack.filePath !== updatedTrack.filePath &&
    !isTrackImporting(updatedTrack);

  set({
    library: mergeLibraryClientState(state.library, library),
    playContextIds,
    manualQueueIds,
    currentTrackId,
  });

  if (!filePathChanged || updatedTrack == null) return;

  const wasPlaying = state.playbackState === "playing";
  const positionSeconds = state.positionSeconds;

  void (async () => {
    try {
      await audio.load(updatedTrack.filePath);
      if (positionSeconds > 0) {
        const duration = updatedTrack.durationSeconds ?? 0;
        if (duration > 0) {
          audio.seek(Math.min(positionSeconds / duration, 1));
        }
      }
      if (wasPlaying) {
        audio.play();
        startPositionPoll(set, get);
        set({ playbackState: "playing" });
      } else {
        stopPositionPoll(set);
        set({ playbackState: "paused", positionSeconds });
      }
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      console.error("Failed to reload converted track:", err);
      audio.unload();
      stopPositionPoll(set);
      if (isMissingFileError(err)) {
        setLibraryTrackMissingFile(set, updatedTrack.id, true);
      }
      reportUnexpectedError({
        kind: "libraryPlayback",
        err,
        logMessage: `Playback failed after convert: ${message}`,
        details: { afterConvert: true, trackId: updatedTrack.id },
      });
      set({
        playbackState: "stopped",
        positionSeconds: 0,
        seekPreviewRatio: null,
      });
    }
  })();
}

async function restorePlaybackSession(
  library: Track[],
  set: (
    partial:
      Partial<PlayerState> | ((state: PlayerState) => Partial<PlayerState>),
  ) => void,
): Promise<void> {
  let session;
  try {
    session = await getPlaybackSession();
  } catch (err) {
    console.error("getPlaybackSession failed:", err);
    return;
  }
  if (!session) return;

  const pruned = prunePlaybackSession(session, library);
  const playbackPrefs = {
    shuffle: session.shuffle,
    repeatMode: parseRepeatMode(session.repeatMode),
  };

  if (!pruned) {
    set(playbackPrefs);
    return;
  }

  set({
    ...playbackPrefs,
    playContextIds: pruned.playContextIds,
    manualQueueIds: pruned.manualQueueIds,
  });

  if (pruned.currentTrackId === null) return;

  const track = library.find((t) => t.id === pruned.currentTrackId);
  if (!track) return;

  try {
    await audio.load(track.filePath);
    const duration = audio.getDurationSeconds();
    const position =
      duration > 0 ? Math.min(pruned.positionSeconds, duration) : 0;
    if (position > 0 && duration > 0) {
      audio.seek(position / duration);
    }
    set({
      currentTrackId: pruned.currentTrackId,
      playbackState: "paused",
      positionSeconds: position,
    });
  } catch (err) {
    console.error("Failed to restore playback session:", err);
    set({
      currentTrackId: pruned.currentTrackId,
      playbackState: "stopped",
      positionSeconds: 0,
      seekPreviewRatio: null,
    });
  }
}

function persistListenEvent(
  payload: ListenEventPayload,
  get: () => PlayerState,
): void {
  const track = get().library.find((t) => t.id === payload.trackId);
  if (!track) return;

  void recordListenEvent(payload)
    .then((result) => {
      // Skips move popularity scores too, so refresh them whether or not the listen counted.
      usePopularityStore.getState().invalidate();
      if (!result.counted) return;
      get().updateTrackInLibrary({
        ...track,
        playCount: result.playCount,
        lastPlayedAt: result.lastPlayedAt || null,
      });
    })
    .catch((err) => {
      console.error("recordListenEvent failed:", err);
    });
}

function flushListenClose(
  completion: ListenCompletion,
  get: () => PlayerState,
): void {
  const payload = closeListen(completion);
  if (payload) persistListenEvent(payload, get);
}

/** Flush any open library listen (e.g. app quit). */
export async function flushOpenListenOnQuit(): Promise<void> {
  const payload = closeListen("interrupted");
  if (!payload) return;
  try {
    await recordListenEvent(payload);
  } catch (err) {
    console.error("recordListenEvent on quit failed:", err);
  }
}

export const usePlayerStore = create<PlayerState>((set, get) => {
  audio.onEnd(() => {
    if (audio.consumeCrossfadeHandledEnd()) return;

    const { currentTrackId, repeatMode } = get();
    if (!currentTrackId) {
      stopPositionPoll(set);
      set({
        playbackState: "stopped",
        positionSeconds: 0,
        seekPreviewRatio: null,
      });
      return;
    }

    if (!isCdTrackListId(currentTrackId)) {
      flushListenClose("natural_end", get);
    }

    const order = getPlaybackOrder(get);
    const nextId = getNextSkippingKnownUnplayable(
      order,
      currentTrackId,
      repeatMode,
      get().library,
      getAutoplayNextId,
      (skippedId) => notifySkippedMissing(get, skippedId),
    );
    if (nextId !== null) {
      void get().playTrack(nextId, { getNextId: getAutoplayNextId });
      return;
    }

    handleQueueEnd(set);
  });

  // A file stopped answering mid-track (a dropped network share): the audio
  // has already run out. Stop, then flag the track (or its whole folder).
  audio.onFileError((error) => {
    const trackId = get().currentTrackId;
    audio.unload();
    stopPositionPoll(set);
    set({
      playbackState: "stopped",
      seekPreviewRatio: null,
    });
    if (trackId === null) return;
    // A read that failed says the folder is gone; one that just never came
    // back may be a share slow to wake, so the folder is checked first.
    void flagUnplayableTrack(
      set,
      get,
      trackId,
      error.stalled ? {} : { error: error.message },
    ).then((flagged) => {
      if (flagged) return;
      reportUnexpectedError({
        kind: "libraryPlayback",
        err: error.message,
        logMessage: `Playback failed: ${error.message}`,
      });
    });
  });

  audio.onCdError((error) => {
    reportCdPlaybackFailure({
      message: error.message,
      driveId: error.driveId,
      trackNumber: error.trackNumber,
    });
    audio.unload();
    stopPositionPoll(set);
    set({
      playbackState: "stopped",
      seekPreviewRatio: null,
    });
  });

  return {
    library: [],
    libraryLoaded: false,
    playContextIds: [],
    sequentialContextIds: null,
    manualQueueIds: [],
    currentTrackId: null,
    currentPlayable: null,
    cdDriveId: null,
    playbackTracks: [],
    cdQueueContext: null,
    selectedTrackIds: [],
    selectionAnchorId: null,
    playbackState: "stopped",
    positionSeconds: 0,
    seekPreviewRatio: null,
    crossfadeVisual: null,
    volume: 1,
    muted: false,
    balance: 0,
    repeatMode: "off",
    shuffle: false,
    editingTrackIds: [],
    trackEditorInitialTab: "details",
    editingAlbumKey: null,
    albumEditorInitialTab: "details",
    albumEditorAutoOpenMbSearch: false,
    editingArtistKey: null,
    editingGenreKey: null,
    editingArtistBrowseMode: "discography",
    lyricsRevisionByTrackId: {},

    loadLibrary: async (options) => {
      try {
        const loaded = await getLibrary();
        const state = get();
        const library = mergeLibraryClientState(state.library, loaded);
        if (options?.preservePlayback) {
          refreshLibraryPreservingPlayback(library, set, get);
          return;
        }
        set({ library });
        await restorePlaybackSession(library, set);
      } catch (err) {
        console.error("loadLibrary failed:", err);
        reportUnexpectedError({
          kind: "libraryLoad",
          err,
        });
      } finally {
        if (!get().libraryLoaded) set({ libraryLoaded: true });
      }
    },

    stagePendingImportTracks: (tracks) => {
      if (tracks.length === 0) return;
      set((state) => ({
        library: [...state.library, ...tracks],
        selectedTrackIds: prunePendingIds(state.selectedTrackIds),
        selectionAnchorId: isPendingTrackId(state.selectionAnchorId ?? "")
          ? null
          : state.selectionAnchorId,
        playContextIds: prunePendingIds(state.playContextIds),
        manualQueueIds: prunePendingIds(state.manualQueueIds),
      }));
    },

    applyImportTrackUpdates: (activations, removedPendingIds) => {
      if (activations.length === 0 && removedPendingIds.length === 0) return;

      const removeSet = new Set(removedPendingIds);
      const activationMap = new Map(
        activations.map((entry) => [entry.pendingId, entry.track]),
      );

      set((state) => {
        const library = state.library
          .filter((t) => !removeSet.has(t.id))
          .map((t) => {
            const activated = activationMap.get(t.id);
            return activated
              ? { ...activated, importSourcePath: t.importSourcePath }
              : t;
          });

        let selectedTrackIds = state.selectedTrackIds;
        let selectionAnchorId = state.selectionAnchorId;
        let playContextIds = state.playContextIds;
        let manualQueueIds = state.manualQueueIds;
        let currentTrackId = state.currentTrackId;

        for (const { pendingId, track } of activations) {
          selectedTrackIds = selectedTrackIds.map((id) =>
            id === pendingId ? track.id : id,
          );
          if (selectionAnchorId === pendingId) selectionAnchorId = track.id;
          playContextIds = playContextIds.map((id) =>
            id === pendingId ? track.id : id,
          );
          manualQueueIds = manualQueueIds.map((id) =>
            id === pendingId ? track.id : id,
          );
          if (currentTrackId === pendingId) currentTrackId = track.id;
        }

        for (const pendingId of removedPendingIds) {
          selectedTrackIds = selectedTrackIds.filter((id) => id !== pendingId);
          if (selectionAnchorId === pendingId) selectionAnchorId = null;
          playContextIds = playContextIds.filter((id) => id !== pendingId);
          manualQueueIds = manualQueueIds.filter((id) => id !== pendingId);
          if (currentTrackId === pendingId) currentTrackId = null;
        }

        return {
          library,
          selectedTrackIds,
          selectionAnchorId,
          playContextIds,
          manualQueueIds,
          currentTrackId,
        };
      });
    },

    importFromPaths: (paths) => {
      startLibraryImport(paths);
    },

    addToLibrary: async () => {
      await pickAndImportLibraryPaths();
    },

    selectTracksInList: (id, orderedIds, modifiers) => {
      if (isPendingTrackId(id)) return;
      const { selectedTrackIds, selectionAnchorId } = get();
      const interactiveIds = orderedIds.filter(
        (trackId) => !isPendingTrackId(trackId),
      );
      const result = applyTrackSelection(
        id,
        interactiveIds,
        selectedTrackIds,
        selectionAnchorId,
        modifiers,
      );
      set({
        selectedTrackIds: result.selectedIds.filter(
          (trackId) => !isPendingTrackId(trackId),
        ),
        selectionAnchorId:
          result.anchorId != null && isPendingTrackId(result.anchorId)
            ? null
            : result.anchorId,
      });
    },

    clearSelection: () =>
      set({ selectedTrackIds: [], selectionAnchorId: null }),

    playTracks: async (ids, startId) => {
      const playableIds = ids.filter((id) => !isPendingTrackId(id));
      if (playableIds.length === 0) return;
      if (!playableIds.includes(startId) || isPendingTrackId(startId)) return;
      const ordered = get().shuffle
        ? shuffleNewTrackList(playableIds, startId)
        : playableIds;
      set({
        playContextIds: ordered,
        sequentialContextIds: get().shuffle ? playableIds : null,
        cdDriveId: null,
        playbackTracks: [],
      });
      await get().playTrack(startId);
    },

    playCdTracks: async (driveId, tracks, startTrackNumber) => {
      if (tracks.length === 0) return;
      const startId = trackListIdForPlayable({
        type: "cd",
        driveId,
        trackNumber: startTrackNumber,
      });
      const playbackTracks = cdPlaybackTracks(driveId, tracks);
      const orderedIds = playbackTracks.map((track) => track.id);
      if (!orderedIds.includes(startId)) return;

      const contextIds = get().shuffle
        ? shuffleNewTrackList(orderedIds, startId)
        : orderedIds;
      set({ sequentialContextIds: get().shuffle ? orderedIds : null });

      await playResolvedPlayable(
        { type: "cd", driveId, trackNumber: startTrackNumber },
        set,
        get,
        {
          playContextIds: contextIds,
          playbackTracks,
          cdDriveId: driveId,
        },
      );
    },

    stopCdPlaybackForDrive: (driveId) => {
      const state = get();
      const playingFromDrive =
        state.cdDriveId === driveId ||
        (state.currentPlayable?.type === "cd" &&
          state.currentPlayable.driveId === driveId);
      if (!playingFromDrive) return;

      audio.unload();
      stopPositionPoll(set);
      set({
        cdDriveId: null,
        playbackTracks: [],
        currentPlayable: null,
        playContextIds: [],
        currentTrackId: null,
        playbackState: "stopped",
        positionSeconds: 0,
        seekPreviewRatio: null,
      });
    },

    playTrack: async (id, options) => {
      if (isPendingTrackId(id)) return;

      if (isCdTrackListId(id)) {
        const state = get();
        const driveId =
          state.cdDriveId ??
          (state.cdQueueContext?.tracks.some((track) => track.id === id)
            ? state.cdQueueContext.driveId
            : null);
        const playable = playableRefFromTrackListId(id, driveId);
        if (!playable) return;

        const cdTracks =
          state.playbackTracks.length > 0 && state.cdDriveId === driveId
            ? state.playbackTracks
            : state.cdQueueContext?.driveId === driveId
              ? state.cdQueueContext.tracks
              : state.playbackTracks;

        const playContextIds = cdPlayContextIds({
          ...state,
          cdDriveId: driveId,
          playbackTracks: cdTracks,
        });

        await playResolvedPlayable(playable, set, get, {
          cdDriveId: driveId,
          playbackTracks: cdTracks,
          ...(playContextIds.length > 0 ? { playContextIds } : {}),
        });
        return;
      }

      const track = get().library.find((t) => t.id === id);
      if (!track || isTrackImporting(track)) return;

      const hadContext = get().playContextIds.length > 0;
      if (!hadContext && get().library.length > 0) {
        set({ playContextIds: interactiveLibraryIds(get().library) });
      }
      if (!hadContext && get().shuffle && get().playContextIds.length > 1) {
        set({
          sequentialContextIds: get().playContextIds,
          playContextIds: shuffleTrackList(get().playContextIds, id),
        });
      }

      if (isTrackKnownUnplayable(track)) {
        handlePlaybackFileMissing(set, get, id);
        await advanceToPlayableInOrder(
          set,
          get,
          id,
          options?.getNextId ?? getManualNextId,
        );
        return;
      }

      await playResolvedPlayable({ type: "library", trackId: id }, set, get, {
        getNextId: options?.getNextId,
      });
    },

    pause: () => {
      const positionSeconds = audio.getPositionSeconds();
      audio.pause();
      stopPositionPoll(set);
      pauseListenAccumulation();
      set({ playbackState: "paused", positionSeconds });
    },

    resume: () => {
      const state = get();
      if (
        state.currentPlayable?.type === "cd" &&
        isCdImportBlockingPlayback(state.currentPlayable.driveId)
      ) {
        return;
      }
      audio.play();
      resumeListenAccumulation();
      set({ playbackState: "playing" });
      startPositionPoll(set, get);
    },

    togglePlayPause: () => {
      if (get().playbackState === "playing") {
        get().pause();
      } else {
        playOrResume();
      }
    },

    seek: (ratio) => {
      const state = get();
      const requested = seekRatioToPositionSeconds(
        state.library,
        state.currentTrackId,
        ratio,
        state.playbackTracks,
      );
      audio.seek(ratio);
      const fromAudio = audio.getPositionSeconds();
      // The engine clamps near the end. Trust that reading only once it has
      // arrived at the request — the pre-seek clock must not win.
      const positionSeconds =
        Math.abs(fromAudio - requested) <= 0.5 ? fromAudio : requested;
      pinPlaybackPosition(positionSeconds);
      notifyLivePosition(positionSeconds);
      set({
        positionSeconds,
        seekPreviewRatio: null,
      });
    },

    beginSeekPreview: () => {
      const state = get();
      const audioDuration = audio.getDurationSeconds();
      let duration = audioDuration;
      if (!duration) {
        duration =
          findPlaybackTrack({
            library: state.library,
            playbackTracks: state.playbackTracks,
            currentTrackId: state.currentTrackId,
          })?.durationSeconds ?? 0;
      }
      const position =
        audioDuration > 0 ? audio.getPositionSeconds() : state.positionSeconds;
      const ratio = duration > 0 ? position / duration : 0;
      set({ seekPreviewRatio: ratio });
    },

    updateSeekPreview: (ratio) => {
      // Late range `change` after pointerup must not re-enter preview mode.
      if (get().seekPreviewRatio === null) return;
      set({ seekPreviewRatio: ratio });
    },

    commitSeekPreview: (ratio) => {
      get().seek(ratio);
    },

    seekRelative: (deltaSeconds) => {
      const state = get();
      if (!state.currentTrackId) return;
      let duration = audio.getDurationSeconds();
      if (!duration) {
        duration =
          findPlaybackTrack({
            library: state.library,
            playbackTracks: state.playbackTracks,
            currentTrackId: state.currentTrackId,
          })?.durationSeconds ?? 0;
      }
      if (!duration) return;
      const position = resolvePlaybackDisplaySeconds(
        audio.getPositionSeconds(),
      );
      const next = Math.max(0, Math.min(duration, position + deltaSeconds));
      audio.seek(next / duration);
      pinPlaybackPosition(next);
      notifyLivePosition(next);
      set({ positionSeconds: next, seekPreviewRatio: null });
    },

    previousTrack: () => {
      const fromTrackId = getManualAdvanceFromTrackId(get);
      const { repeatMode } = get();
      const order = getPlaybackOrder(get);
      if (!fromTrackId || order.length === 0) return;

      const now = Date.now();
      const isQuickSecondPress =
        now - lastPreviousPressAt < PREVIOUS_DOUBLE_TAP_MS;
      lastPreviousPressAt = now;

      if (isQuickSecondPress) {
        const prevId = getNextSkippingKnownUnplayable(
          order,
          fromTrackId,
          repeatMode,
          get().library,
          getManualPreviousId,
          (skippedId) => notifySkippedMissing(get, skippedId),
        );
        if (prevId !== null) {
          const prevPlayable: PlayableRef = {
            type: "library",
            trackId: prevId,
          };
          if (tryStartManualCrossfade(set, get, prevPlayable, prevId)) {
            return;
          }
          void get().playTrack(prevId, { getNextId: getManualPreviousId });
        }
        return;
      }

      get().seek(0);
    },

    nextTrack: () => {
      const fromTrackId = getManualAdvanceFromTrackId(get);
      const { repeatMode } = get();
      const order = getPlaybackOrder(get);
      if (!fromTrackId || order.length === 0) return;
      const nextId = getNextSkippingKnownUnplayable(
        order,
        fromTrackId,
        repeatMode,
        get().library,
        getManualNextId,
        (skippedId) => notifySkippedMissing(get, skippedId),
      );
      if (nextId !== null) {
        const nextPlayable: PlayableRef = { type: "library", trackId: nextId };
        if (tryStartManualCrossfade(set, get, nextPlayable, nextId)) {
          return;
        }
        void get().playTrack(nextId, { getNextId: getManualNextId });
      }
    },

    setVolume: (volume) => {
      const clamped = Math.max(0, Math.min(1, volume));
      const muted = get().muted;
      if (!muted) {
        audio.setVolume(clamped);
      }
      if (clamped > 0 && muted) {
        audio.setMuted(false);
        audio.setVolume(clamped);
        set({ volume: clamped, muted: false });
        return;
      }
      set({ volume: clamped });
    },

    setBalance: (balance) => {
      const clamped = Math.max(-1, Math.min(1, balance));
      audio.setBalance(clamped);
      set({ balance: clamped });
    },

    toggleMute: () => {
      const muted = !get().muted;
      audio.setMuted(muted);
      if (!muted) {
        audio.setVolume(get().volume);
      }
      set({ muted });
    },

    addToQueue: (ids) => {
      const state = get();
      const libraryIds = new Set(
        state.library.filter((t) => !isTrackImporting(t)).map((t) => t.id),
      );
      const valid = ids.filter((id) => libraryIds.has(id));
      if (valid.length === 0) return;

      const setListWasEmpty =
        state.currentTrackId === null &&
        state.playContextIds.length === 0 &&
        state.manualQueueIds.length === 0;

      let addedIds: TrackListId[] = [];
      set((s) => {
        const existing = new Set(s.manualQueueIds);
        const toAdd = valid.filter((id) => !existing.has(id));
        if (toAdd.length === 0) return s;
        addedIds = toAdd;
        return { manualQueueIds: [...s.manualQueueIds, ...toAdd] };
      });

      if (addedIds.length > 0) {
        showQueueAddedToast(addedIds, get().library);
        if (setListWasEmpty) {
          void primeTrackPaused(addedIds[0], get().library, set, get);
        }
      }
    },

    addCdToQueue: (driveId, tracks) => {
      if (tracks.length === 0 || isCdImportBlockingPlayback(driveId)) return;

      const playbackTracks = cdPlaybackTracks(driveId, tracks);
      const ids = playbackTracks.map((track) => track.id);
      const state = get();
      const setListWasEmpty =
        state.currentTrackId === null &&
        state.playContextIds.length === 0 &&
        state.manualQueueIds.length === 0;

      let addedIds: TrackListId[] = [];
      set((s) => {
        const existing = new Set(s.manualQueueIds);
        const toAdd = ids.filter((id) => !existing.has(id));
        if (toAdd.length === 0) return s;
        addedIds = toAdd;
        return {
          manualQueueIds: [...s.manualQueueIds, ...toAdd],
          cdQueueContext: { driveId, tracks: playbackTracks },
        };
      });

      if (addedIds.length === 0) return;

      const addedTracks = playbackTracks.filter((track) =>
        addedIds.includes(track.id),
      );
      showQueueAddedToastForTracks(addedTracks);
      if (setListWasEmpty) {
        void primeCdTrackPaused(driveId, playbackTracks, addedIds[0], set);
      }
    },

    removeFromQueue: (id) => {
      set((state) => ({
        manualQueueIds: state.manualQueueIds.filter(
          (trackId) => trackId !== id,
        ),
      }));
    },

    clearSetList: () => {
      const { currentTrackId } = get();
      if (currentTrackId !== null) {
        audio.unload();
        stopPositionPoll(set);
      }
      set({
        playContextIds: [],
        manualQueueIds: [],
        currentTrackId: null,
        currentPlayable: null,
        cdDriveId: null,
        playbackTracks: [],
        cdQueueContext: null,
        playbackState: "stopped",
        positionSeconds: 0,
        seekPreviewRatio: null,
      });
    },

    cycleRepeat: () =>
      set((state) => ({ repeatMode: cycleRepeatMode(state.repeatMode) })),

    toggleRepeat: () =>
      set((state) => ({ repeatMode: toggleRepeatMode(state.repeatMode) })),

    toggleShuffle: () => {
      const state = get();
      const next = !state.shuffle;
      if (!next) {
        const restored = restoreSequentialOrder(
          state.playContextIds,
          state.sequentialContextIds,
        );
        set({
          shuffle: false,
          sequentialContextIds: null,
          ...(restored ? { playContextIds: restored } : {}),
        });
        return;
      }
      if (state.playContextIds.length === 0) {
        set({ shuffle: true });
        return;
      }
      set({
        shuffle: true,
        sequentialContextIds: state.playContextIds,
        playContextIds: shuffleTrackList(
          state.playContextIds,
          state.currentTrackId,
        ),
      });
    },

    openTrackEditor: (ids, options) => {
      const list = (Array.isArray(ids) ? ids : [ids])
        .filter((id) => !isPendingTrackId(id))
        .filter((id, index, all) => all.indexOf(id) === index);
      if (list.length === 0) return;
      set({
        editingTrackIds: list,
        trackEditorInitialTab: options?.tab ?? "details",
        editingAlbumKey: null,
        editingArtistKey: null,
        editingGenreKey: null,
      });
    },
    closeTrackEditor: () =>
      set({ editingTrackIds: [], trackEditorInitialTab: "details" }),
    openAlbumEditor: (albumKey, options) =>
      set({
        editingAlbumKey: albumKey,
        albumEditorInitialTab: options?.tab ?? "details",
        albumEditorAutoOpenMbSearch: options?.autoOpenMbSearch ?? false,
        editingTrackIds: [],
        trackEditorInitialTab: "details",
        editingArtistKey: null,
        editingGenreKey: null,
      }),
    closeAlbumEditor: () =>
      set({
        editingAlbumKey: null,
        albumEditorInitialTab: "details",
        albumEditorAutoOpenMbSearch: false,
      }),
    clearAlbumEditorAutoOpenMbSearch: () =>
      set({ albumEditorAutoOpenMbSearch: false }),
    openArtistEditor: (artistKey, browseMode) =>
      set({
        editingArtistKey: artistKey,
        editingArtistBrowseMode: browseMode,
        editingTrackIds: [],
        trackEditorInitialTab: "details",
        editingAlbumKey: null,
        editingGenreKey: null,
      }),
    closeArtistEditor: () => set({ editingArtistKey: null }),
    openGenreEditor: (genreKey) =>
      set({
        editingGenreKey: genreKey,
        editingTrackIds: [],
        trackEditorInitialTab: "details",
        editingAlbumKey: null,
        editingArtistKey: null,
      }),
    closeGenreEditor: () => set({ editingGenreKey: null }),
    updateTrackInLibrary: (track) =>
      set((s) => ({
        library: s.library.map((t) => (t.id === track.id ? track : t)),
      })),
    updateTracksInLibrary: (tracks) =>
      set((s) => {
        const byId = new Map(tracks.map((t) => [t.id, t]));
        return {
          library: s.library.map((t) => byId.get(t.id) ?? t),
        };
      }),
    notifyTrackLyricsUpdated: (trackId) =>
      set((s) => ({
        lyricsRevisionByTrackId: {
          ...s.lyricsRevisionByTrackId,
          [trackId]: (s.lyricsRevisionByTrackId[trackId] ?? 0) + 1,
        },
      })),

    removeTrackFromLibrary: async (id, deleteFromDisk) => {
      await get().removeTracksFromLibrary([id], deleteFromDisk);
    },

    removeTracksFromLibrary: async (ids, deleteFromDisk) => {
      const unique = [...new Set(ids)];
      if (unique.length === 0) return;

      let unreachable = 0;
      for (const id of unique) {
        if ((await removeTrack(id, deleteFromDisk)) === "keptUnreachable") {
          unreachable += 1;
        }
      }
      const unreachableToast = removedFilesUnreachablePayload(unreachable);
      if (unreachableToast) {
        useBackgroundTasksStore.getState().showToast(unreachableToast);
      }

      const state = get();
      const removed = new Set(unique);
      const wasCurrent =
        state.currentTrackId !== null && removed.has(state.currentTrackId);

      if (wasCurrent) {
        audio.unload();
        stopPositionPoll(set);
      }

      const library = state.library.filter((t) => !removed.has(t.id));
      // An editor stays open while its album or artist keeps a track.
      const groups = libraryGroups();
      const keepsTrack = (group: { tracks: Track[] } | undefined) =>
        group?.tracks.some((t) => !removed.has(t.id)) ?? false;
      const editingAlbumKey =
        state.editingAlbumKey != null &&
        keepsTrack(groups.albumsByKey.get(state.editingAlbumKey))
          ? state.editingAlbumKey
          : null;
      const editingArtistKey =
        state.editingArtistKey != null &&
        keepsTrack(
          artistByKey(
            groups,
            state.editingArtistBrowseMode,
            state.editingArtistKey,
          ),
        )
          ? state.editingArtistKey
          : null;
      const editingGenreKey =
        state.editingGenreKey != null &&
        groupTracksIntoGenres(library).some(
          (g) => g.key === state.editingGenreKey,
        )
          ? state.editingGenreKey
          : null;

      set({
        library,
        playContextIds: pruneIdsMany(state.playContextIds, removed),
        manualQueueIds: pruneIdsMany(state.manualQueueIds, removed),
        currentTrackId:
          state.currentTrackId !== null && removed.has(state.currentTrackId)
            ? null
            : state.currentTrackId,
        selectedTrackIds: pruneIdsMany(state.selectedTrackIds, removed),
        selectionAnchorId:
          state.selectionAnchorId !== null &&
          removed.has(state.selectionAnchorId)
            ? null
            : state.selectionAnchorId,
        playbackState: wasCurrent ? "stopped" : state.playbackState,
        positionSeconds: wasCurrent ? 0 : state.positionSeconds,
        editingTrackIds: state.editingTrackIds.filter((id) => !removed.has(id)),
        editingAlbumKey,
        editingArtistKey,
        editingGenreKey,
      });
    },
  };
});
