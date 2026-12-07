import { useEffect, useMemo, useRef, useState, useCallback } from "react";
import { describeSourceError } from "@/lib/files/sourceAccess";
import { useTranslation } from "react-i18next";
import { useArtFileDrop } from "@/hooks/useArtFileDrop";
import { useAssetUrl } from "@/hooks/useAssetUrl";
import { useFocusTrap } from "@/hooks/useFocusTrap";
import { useResetOnOpen } from "@/hooks/useResetOnOpen";
import { useEditorDiscardPrompt } from "@/hooks/useEditorDiscardPrompt";
import {
  bulkSaveFooterProps,
  bulkSaveLabel,
  useCancellableBulkSave,
} from "@/hooks/useCancellableBulkSave";
import { parseArtistField } from "@/lib/artists/artistNames";
import { collectArtistNameSuggestions } from "@/lib/artists/artistNameSuggestions";
import {
  collectGenreSuggestions,
  collectAlbumSuggestions,
} from "@/lib/tracks/trackFieldSuggestions";
import { parseTrackMetadata } from "@/lib/metadata";
import {
  buildTrackMetadataFromForm,
  isLyricsInstrumentalMixed,
  isTrackEditorFieldMixed,
  lyricsEditorStateEqual,
  sharedArtPath,
  sharedString,
  trackEditorFormsEqual,
  trackEditorMetadataFormsEqual,
  tracksToForm,
  type TrackEditorForm,
  type TrackEditorFormField,
} from "@/lib/tracks/trackMetadataForm";
import {
  discoverTrackFileMissing,
  isMissingFileError,
  missingFileErrorDetail,
  withTrackMissingFile,
} from "@/lib/tracks/missingFileTrack";
import {
  LYRICS_FETCH_NOT_FOUND,
  createLyricsFetchFeedback,
  lyricsFetchFailureFeedback,
  type LyricsFetchFeedback,
  type LyricsLibraryTrackRef,
} from "@/lib/lyrics/lyricsFetch";
import {
  runLyricsFetchInBackground,
  searchLyricsOptionsInBackground,
} from "@/lib/lyrics/lyricsFetchToast";
import {
  showBulkTrackMetadataSaveToast,
  showTagWriteSavedToast,
} from "@/lib/tracks/trackMetadataToast";
import { useTagWriteConfirmStore } from "@/store/useTagWriteConfirmStore";
import { fetchCoverArtCandidates } from "@/lib/albums/albumArtFetch";
import { refreshArtDisplay } from "@/lib/art/artDisplayCache";
import {
  preloadCoverArtThumbs,
  previewSrcForFetchedCover,
} from "@/lib/art/coverArtThumbs";
import {
  cacheArtFromFile,
  cacheArtFromUrl,
  getTrackLyrics,
  pickImageFile,
  recordLyricsAttempt,
  setTrackRating,
  warmMusicBrainzEntity,
  writeTrackMetadata,
} from "@/lib/tauri";
import {
  rematchRecordingFromCachedRelease,
  deriveRecordingFromCachedRelease,
} from "@/lib/musicbrainz/musicBrainzReleaseRecordings";
import { albumForTrack, albumKeyForTrack } from "@/lib/grouping/libraryGroups";
import { useLibraryGroups } from "@/store/useLibraryGroupingStore";
import { usePlayerStore, type TrackEditorTab } from "@/store/usePlayerStore";
import { useLyricsFetchStore } from "@/store/useLyricsFetchStore";
import type { CoverArtCandidate } from "@/types/coverArt";
import type { Track } from "@/types/track";
import type {
  LyricsFormat,
  LyricsLine,
  LyricsSearchCandidate,
  LyricsSource,
} from "@/types/lyrics";
import { EditorSaveButton } from "@/components/EditorSaveButton/EditorSaveButton";
import { EditorDiscardOverlay } from "@/components/EditorDiscardOverlay/EditorDiscardOverlay";
import {
  Modal,
  ModalBody,
  ModalDescription,
  ModalFooter,
  ModalHeader,
  ModalHeaderMain,
  ModalTitle,
} from "@/components/common/Modal/Modal";
import { Tab, TabList, TabPanel, Tabs } from "@/components/common/Tabs/Tabs";
import { EntityArt } from "@/components/EntityArt/EntityArt";
import { AlbumArtPicker } from "@/components/AlbumEditor/AlbumArtPicker";
import { AlbumEditorArtTab } from "@/components/AlbumEditor/AlbumEditorArtTab";
import { ImageCropModal } from "@/components/common/ImageCropModal/ImageCropModal";
import type { ImageCrop } from "@/lib/art/imageCrop";
import { MusicBrainzEditorTab } from "@/components/MusicBrainzEditorTab/MusicBrainzEditorTab";
import { TrackEditorDetailsTab } from "./TrackEditorDetailsTab";
import { TrackEditorFileTab } from "./TrackEditorFileTab";
import { TrackEditorLyricsTab } from "./TrackEditorLyricsTab";
import { LyricsCandidatePicker } from "@/components/LyricsCandidatePicker/LyricsCandidatePicker";
import "./TrackEditor.css";

type LoadedTrackLyrics = {
  text: string;
  syncedLines: LyricsLine[] | null;
  source: LyricsSource;
  instrumental: boolean;
};

async function loadTrackLyrics(track: Track): Promise<LoadedTrackLyrics> {
  const empty: LoadedTrackLyrics = {
    text: "",
    syncedLines: null,
    source: null,
    instrumental: false,
  };

  try {
    const dbLyrics = await getTrackLyrics(track.id);
    if (dbLyrics?.format === "instrumental") {
      return {
        text: "",
        syncedLines: null,
        source: dbLyrics.source,
        instrumental: true,
      };
    }
    if (dbLyrics?.plainText) {
      return {
        text: dbLyrics.plainText,
        syncedLines: dbLyrics.format === "line_synced" ? dbLyrics.lines : null,
        source: dbLyrics.source,
        instrumental: false,
      };
    }
  } catch {
    // Fall through to embedded tag / sidecar read.
  }

  try {
    const parsed = await parseTrackMetadata(track.filePath);
    if (parsed.lyrics?.plainText) {
      return {
        text: parsed.lyrics.plainText,
        syncedLines:
          parsed.lyrics.format === "line_synced" ? parsed.lyrics.lines : null,
        source: parsed.lyrics.source,
        instrumental: false,
      };
    }
  } catch {
    return empty;
  }

  return empty;
}

function lyricsFormFieldsFromLoaded(loaded: LoadedTrackLyrics) {
  return {
    lyrics: loaded.text,
    lyricsSyncedLines: loaded.syncedLines,
    lyricsSource: loaded.source,
    lyricsInstrumental: loaded.instrumental,
  };
}

// Previews are staged in the app-data art cache and only written to their
// real destination when the editor saves.
const ART_PREVIEW_KEY = "staging:track-editor";
const ART_DOWNLOAD_KEY = "staging:track-editor-download";

export function TrackEditor() {
  const { t } = useTranslation(["library", "common"]);
  const editingTrackIds = usePlayerStore((s) => s.editingTrackIds);
  const trackEditorInitialTab = usePlayerStore((s) => s.trackEditorInitialTab);
  const library = usePlayerStore((s) => s.library);
  const closeTrackEditor = usePlayerStore((s) => s.closeTrackEditor);
  const openAlbumEditor = usePlayerStore((s) => s.openAlbumEditor);
  const updateTrackInLibrary = usePlayerStore((s) => s.updateTrackInLibrary);
  const updateTracksInLibrary = usePlayerStore((s) => s.updateTracksInLibrary);
  const notifyTrackLyricsUpdated = usePlayerStore(
    (s) => s.notifyTrackLyricsUpdated,
  );

  const tracks = useMemo(
    () =>
      editingTrackIds
        .map((id) => library.find((t) => t.id === id))
        .filter((t): t is Track => t != null),
    [editingTrackIds, library],
  );
  const isBulk = tracks.length > 1;
  const referenceTrack = tracks[0] ?? null;
  const editingKey = editingTrackIds.join(",");
  /** Shared release MBID across the whole album grouping (not just the selection). */
  const groups = useLibraryGroups();
  const albumReleaseMbid = useMemo(() => {
    const anchor = referenceTrack;
    if (anchor == null) return "";
    const albumTracks = albumForTrack(groups, anchor.id)?.tracks ?? [anchor];
    return sharedString(albumTracks, (t) => t.releaseMbid ?? "").trim();
  }, [groups, referenceTrack]);
  const albumHasRelease = albumReleaseMbid !== "";
  const artistSuggestions = useMemo(
    () => collectArtistNameSuggestions(library),
    [library],
  );
  const genreSuggestions = useMemo(
    () => collectGenreSuggestions(library),
    [library],
  );
  const albumSuggestions = useMemo(
    () => collectAlbumSuggestions(library),
    [library],
  );

  const dialogRef = useRef<HTMLDivElement>(null);
  const [activeTab, setActiveTab] = useState<TrackEditorTab>("details");
  const [form, setForm] = useState<TrackEditorForm | null>(null);
  const [originalForm, setOriginalForm] = useState<TrackEditorForm | null>(
    null,
  );
  const [pendingArtPath, setPendingArtPath] = useState<string | null>(null);
  const [originalArtPath, setOriginalArtPath] = useState<string | null>(null);
  const [artSourcePath, setArtSourcePath] = useState<string | null>(null);
  const [artCrop, setArtCrop] = useState<ImageCrop | null>(null);
  const [artMaxEdge, setArtMaxEdge] = useState<number | null>(null);
  const [cropModalSourcePath, setCropModalSourcePath] = useState<string | null>(
    null,
  );
  const [cropInitial, setCropInitial] = useState<ImageCrop | null>(null);
  const [cropInitialMaxEdge, setCropInitialMaxEdge] = useState<number | null>(
    null,
  );
  const [cropApplying, setCropApplying] = useState(false);
  const [preparingEdit, setPreparingEdit] = useState(false);
  const [cropFromFetch, setCropFromFetch] = useState(false);
  const [loadingCoverUrl, setLoadingCoverUrl] = useState<string | null>(null);
  const cropFetchRef = useRef(0);
  const [saveError, setSaveError] = useState<string | null>(null);
  const {
    saving,
    saveProgress,
    cancelRequested,
    begin,
    beginQuick,
    requestCancel,
    isCancelled,
    setProgress,
    finish,
  } = useCancellableBulkSave();
  const [fetchingArt, setFetchingArt] = useState(false);
  const [coverCandidates, setCoverCandidates] = useState<CoverArtCandidate[]>(
    [],
  );
  const [selectedCoverUrl, setSelectedCoverUrl] = useState<string | null>(null);
  const [selectedCoverPreviewSrc, setSelectedCoverPreviewSrc] = useState<
    string | null
  >(null);
  const [fetchMessage, setFetchMessage] = useState<string | null>(null);
  const [lyricsFetchFeedback, setLyricsFetchFeedback] =
    useState<LyricsFetchFeedback | null>(null);
  const [searchingLyricsOptions, setSearchingLyricsOptions] = useState(false);
  // True while the picker shows results the user asked for with "Choose from
  // available options", so backing out is not reported as "not found".
  const lyricsPickedManuallyRef = useRef(false);
  // LRCLIB id of a picked result that Save has not written yet.
  const pendingLyricsAttemptIdRef = useRef<number | null>(null);
  const [lyricsCandidates, setLyricsCandidates] = useState<
    LyricsSearchCandidate[]
  >([]);
  const [artDragOver, setArtDragOver] = useState(false);
  const [artPickerOpen, setArtPickerOpen] = useState(false);
  const artFetchGenRef = useRef(0);
  const [derivedEmptyKind, setDerivedEmptyKind] = useState<
    "resolving" | "releaseCacheMiss" | "unmatched" | null
  >(null);

  const isOpen =
    editingTrackIds.length > 0 && tracks.length > 0 && form != null;
  useResetOnOpen(isOpen, trackEditorInitialTab, activeTab, setActiveTab);

  const lyricsFetchPending = useLyricsFetchStore((s) =>
    referenceTrack
      ? s.fetchingTrackIds.has(referenceTrack.id) ||
        s.queuedTrackIds.has(referenceTrack.id)
      : false,
  );

  const lyricsRevision = usePlayerStore((s) =>
    referenceTrack ? (s.lyricsRevisionByTrackId[referenceTrack.id] ?? 0) : 0,
  );

  const lyricsLibraryTrack = useMemo((): LyricsLibraryTrackRef | null => {
    if (!referenceTrack || !form) return null;
    return {
      title: form.title.trim() || referenceTrack.title,
      artist: form.artist.trim() || referenceTrack.artist?.trim() || "",
      album: form.album.trim() || referenceTrack.album?.trim() || "",
      durationSeconds: referenceTrack.durationSeconds ?? null,
    };
  }, [form, referenceTrack]);

  useFocusTrap(dialogRef, isOpen);

  useEffect(() => {
    if (tracks.length === 0) return;

    const initial = tracksToForm(tracks);
    const initialArt = sharedArtPath(tracks, groups);
    setActiveTab(trackEditorInitialTab);
    setForm(initial);
    setOriginalForm(initial);
    setPendingArtPath(initialArt);
    setOriginalArtPath(initialArt);
    setArtSourcePath(null);
    setArtCrop(null);
    setArtMaxEdge(null);
    setCoverCandidates([]);
    setSelectedCoverUrl(null);
    setSelectedCoverPreviewSrc(null);
    setFetchMessage(null);
    setArtPickerOpen(false);
    artFetchGenRef.current += 1;
    setSaveError(null);
    setDiscardPrompt(false);
    finish();

    pendingLyricsAttemptIdRef.current = null;
    if (!isBulk && referenceTrack) {
      const pending = useLyricsFetchStore
        .getState()
        .takePending(referenceTrack.id);
      lyricsPickedManuallyRef.current = false;
      setLyricsFetchFeedback(pending?.feedback ?? null);
      setLyricsCandidates(pending?.candidates ?? []);
    } else {
      setLyricsFetchFeedback(null);
      setLyricsCandidates([]);
    }

    if (!isBulk && referenceTrack) {
      let cancelled = false;
      void loadTrackLyrics(referenceTrack).then((loadedLyrics) => {
        if (cancelled) return;
        const lyricsUpdate = lyricsFormFieldsFromLoaded(loadedLyrics);
        setForm((prev) => (prev ? { ...prev, ...lyricsUpdate } : prev));
        setOriginalForm((prev) => (prev ? { ...prev, ...lyricsUpdate } : prev));
      });
      return () => {
        cancelled = true;
      };
    }
    // Reset only when the edited selection/tab changes — `tracks` would wipe
    // in-progress edits on library refresh. setDiscardPrompt is stable useState.
    // eslint-disable-next-line react-hooks/exhaustive-deps -- key-gated form reset
  }, [editingKey, trackEditorInitialTab]);

  // Derive recording from cached album release when the track was never stamped.
  useEffect(() => {
    if (!form || !referenceTrack || isBulk) {
      setDerivedEmptyKind(null);
      return;
    }
    if (form.recordingMbid.trim()) {
      setDerivedEmptyKind(null);
      return;
    }
    if (!albumReleaseMbid) {
      setDerivedEmptyKind(null);
      return;
    }

    let cancelled = false;
    setDerivedEmptyKind("resolving");
    void deriveRecordingFromCachedRelease({
      releaseMbid: albumReleaseMbid,
      discNumberForm: form.discNumber,
      trackNumberForm: form.trackNumber,
      discNumber: referenceTrack.discNumber,
      trackNumber: referenceTrack.trackNumber,
    }).then(async (result) => {
      if (cancelled) return;
      if (result.status === "cacheMiss" || result.status === "noRelease") {
        setDerivedEmptyKind("releaseCacheMiss");
        return;
      }
      if (result.status === "unmatched") {
        setDerivedEmptyKind("unmatched");
        return;
      }

      const matched = result.recordingMbid;
      setDerivedEmptyKind(null);
      try {
        const updated = await writeTrackMetadata(
          referenceTrack.id,
          referenceTrack.filePath,
          buildTrackMetadataFromForm(
            referenceTrack,
            { ...form, recordingMbid: matched },
            form,
            referenceTrack.artPath,
            false,
            matched,
          ),
        );
        if (cancelled) return;
        updateTrackInLibrary(updated);
        setForm((prev) => (prev ? { ...prev, recordingMbid: matched } : prev));
        setOriginalForm((prev) =>
          prev ? { ...prev, recordingMbid: matched } : prev,
        );
      } catch {
        if (!cancelled) {
          setForm((prev) =>
            prev ? { ...prev, recordingMbid: matched } : prev,
          );
        }
      }
    });

    return () => {
      cancelled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps -- derive when selection / release / empty recording
  }, [
    editingKey,
    isBulk,
    albumReleaseMbid,
    form?.recordingMbid,
    referenceTrack?.id,
    referenceTrack?.discNumber,
    referenceTrack?.trackNumber,
  ]);

  // Warm MusicBrainz entity cards while the details tab is visible.
  useEffect(() => {
    if (!isOpen || isBulk) return;
    warmMusicBrainzEntity("release", albumReleaseMbid);
    warmMusicBrainzEntity(
      "recording",
      form?.recordingMbid || referenceTrack?.recordingMbid,
    );
  }, [
    isOpen,
    isBulk,
    editingKey,
    albumReleaseMbid,
    form?.recordingMbid,
    referenceTrack?.recordingMbid,
  ]);

  useEffect(() => {
    if (!referenceTrack || isBulk) return;

    return useLyricsFetchStore.subscribe((state, prev) => {
      const next = state.pendingByTrackId[referenceTrack.id];
      const previous = prev.pendingByTrackId[referenceTrack.id];
      if (next && next !== previous) {
        lyricsPickedManuallyRef.current = false;
        setLyricsFetchFeedback(next.feedback);
        setLyricsCandidates(next.candidates);
      }
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps -- subscribe by track id, not object identity
  }, [referenceTrack?.id, isBulk]);

  useEffect(() => {
    if (!referenceTrack || isBulk || lyricsRevision === 0) return;

    let cancelled = false;
    void loadTrackLyrics(referenceTrack).then((loadedLyrics) => {
      if (cancelled) return;
      const lyricsUpdate = lyricsFormFieldsFromLoaded(loadedLyrics);
      setForm((prev) => (prev ? { ...prev, ...lyricsUpdate } : prev));
      setOriginalForm((prev) => (prev ? { ...prev, ...lyricsUpdate } : prev));
    });

    return () => {
      cancelled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps -- reload by track id + lyricsRevision
  }, [referenceTrack?.id, lyricsRevision, isBulk]);

  const artChanged =
    pendingArtPath !== originalArtPath ||
    selectedCoverUrl != null ||
    artSourcePath != null;

  const hasChanges =
    form != null &&
    originalForm != null &&
    (!trackEditorFormsEqual(form, originalForm) || artChanged);

  const {
    discardPrompt,
    setDiscardPrompt,
    requestClose,
    handleBackdropClick,
    dismissDiscardPrompt,
  } = useEditorDiscardPrompt(hasChanges, closeTrackEditor, saving);

  const footerCancel = bulkSaveFooterProps({
    saving,
    saveProgress,
    cancelRequested,
    requestCancel,
    requestClose,
    t,
  });

  const setField = (field: TrackEditorFormField, value: string) => {
    setForm((prev) => (prev ? { ...prev, [field]: value } : prev));
  };

  const setLyrics = useCallback(
    (update: {
      text: string;
      syncedLines: LyricsLine[] | null;
      format: LyricsFormat;
    }) => {
      setForm((prev) => {
        if (!prev || !originalForm) {
          return prev;
        }

        const nextLyrics = {
          lyrics: update.text,
          lyricsSyncedLines: update.syncedLines,
          lyricsInstrumental: false,
        };

        if (lyricsEditorStateEqual(nextLyrics, originalForm)) {
          if (lyricsEditorStateEqual(prev, originalForm)) {
            return prev;
          }

          return {
            ...prev,
            lyrics: originalForm.lyrics,
            lyricsSyncedLines: originalForm.lyricsSyncedLines,
            lyricsSource: originalForm.lyricsSource,
            lyricsInstrumental: originalForm.lyricsInstrumental,
          };
        }

        if (lyricsEditorStateEqual(nextLyrics, prev)) {
          return prev;
        }

        return {
          ...prev,
          lyrics: update.text,
          lyricsSyncedLines: update.syncedLines,
          lyricsSource: "manual",
          lyricsInstrumental: false,
        };
      });
      setLyricsFetchFeedback(null);
    },
    [originalForm],
  );

  const setLyricsInstrumental = useCallback(
    (instrumental: boolean) => {
      setForm((prev) => {
        if (!prev || !originalForm) return prev;
        if (instrumental === prev.lyricsInstrumental) return prev;

        // Keep lyrics in form state while marked instrumental so a quick
        // retoggle restores them; save ignores text when instrumental is set.
        const next = {
          ...prev,
          lyricsInstrumental: instrumental,
        };

        if (lyricsEditorStateEqual(next, originalForm)) {
          return {
            ...prev,
            lyrics: originalForm.lyrics,
            lyricsSyncedLines: originalForm.lyricsSyncedLines,
            lyricsSource: originalForm.lyricsSource,
            lyricsInstrumental: originalForm.lyricsInstrumental,
          };
        }

        return next;
      });
      setLyricsFetchFeedback(null);
    },
    [originalForm],
  );

  const handleFetchLyrics = useCallback(async () => {
    if (!referenceTrack || lyricsFetchPending) return;

    setLyricsFetchFeedback(null);
    setSaveError(null);

    const artist = form?.artist.trim() || referenceTrack.artist?.trim() || "";
    const albumArtist =
      form?.albumArtist.trim() || referenceTrack.albumArtist?.trim() || "";
    const title = form?.title.trim() || referenceTrack.title.trim();
    const album = form?.album.trim() || referenceTrack.album?.trim() || "";

    if (!artist || !title) {
      setLyricsFetchFeedback(
        createLyricsFetchFeedback(
          t("library:editor.lyrics.artistTitleRequired"),
        ),
      );
      return;
    }

    if (!referenceTrack.durationSeconds) {
      setLyricsFetchFeedback(
        createLyricsFetchFeedback(t("library:editor.lyrics.durationRequired")),
      );
      return;
    }

    setLyricsCandidates([]);
    runLyricsFetchInBackground(referenceTrack.id, title, {
      artist,
      albumArtist,
      title,
      album,
      durationSeconds: referenceTrack.durationSeconds,
    });
  }, [lyricsFetchPending, form, referenceTrack, t]);

  const handleChooseLyrics = useCallback(async () => {
    if (!referenceTrack || lyricsFetchPending || searchingLyricsOptions) return;

    setLyricsFetchFeedback(null);
    setSaveError(null);

    const artist = form?.artist.trim() || referenceTrack.artist?.trim() || "";
    const albumArtist =
      form?.albumArtist.trim() || referenceTrack.albumArtist?.trim() || "";
    const title = form?.title.trim() || referenceTrack.title.trim();
    const album = form?.album.trim() || referenceTrack.album?.trim() || "";

    if (!artist || !title) {
      setLyricsFetchFeedback(
        createLyricsFetchFeedback(
          t("library:editor.lyrics.artistTitleRequired"),
        ),
      );
      return;
    }

    if (!referenceTrack.durationSeconds) {
      setLyricsFetchFeedback(
        createLyricsFetchFeedback(t("library:editor.lyrics.durationRequired")),
      );
      return;
    }

    setSearchingLyricsOptions(true);
    try {
      const candidates = await searchLyricsOptionsInBackground(
        referenceTrack.id,
        title,
        {
          artist,
          albumArtist,
          title,
          album,
          durationSeconds: referenceTrack.durationSeconds,
        },
      );
      if (candidates.length === 0) {
        setLyricsFetchFeedback(LYRICS_FETCH_NOT_FOUND);
        return;
      }
      lyricsPickedManuallyRef.current = true;
      setLyricsCandidates(candidates);
    } catch (err) {
      setLyricsFetchFeedback(lyricsFetchFailureFeedback(err));
    } finally {
      setSearchingLyricsOptions(false);
    }
  }, [lyricsFetchPending, searchingLyricsOptions, form, referenceTrack, t]);

  // Picking a result only stages it in the form; it is written on Save.
  const handleSelectLyricsCandidate = useCallback(
    (candidate: LyricsSearchCandidate) => {
      lyricsPickedManuallyRef.current = false;
      setLyricsCandidates([]);
      setLyricsFetchFeedback(null);
      setSaveError(null);
      pendingLyricsAttemptIdRef.current = candidate.id;
      setForm((prev) => {
        if (!prev || !originalForm) return prev;
        const next = {
          ...prev,
          lyrics: candidate.lyrics.plainText,
          lyricsSyncedLines:
            candidate.lyrics.format === "line_synced"
              ? candidate.lyrics.lines
              : null,
          lyricsSource: "lrclib" as const,
          lyricsInstrumental: false,
        };
        return next;
      });
      if (referenceTrack) {
        useLyricsFetchStore.getState().clearPending(referenceTrack.id);
      }
    },
    [originalForm, referenceTrack],
  );

  const handleDismissLyricsCandidates = useCallback(() => {
    setLyricsCandidates([]);
    if (!lyricsPickedManuallyRef.current) {
      setLyricsFetchFeedback(LYRICS_FETCH_NOT_FOUND);
    }
    lyricsPickedManuallyRef.current = false;
    if (referenceTrack) {
      useLyricsFetchStore.getState().clearPending(referenceTrack.id);
    }
  }, [referenceTrack]);

  const setRating = useCallback((rating: number) => {
    setForm((prev) => (prev ? { ...prev, rating } : prev));
  }, []);

  const applyArtPath = async (
    sourcePath: string,
    crop: ImageCrop | null = null,
    maxEdge: number | null = null,
  ) => {
    if (!referenceTrack) return;
    setSaveError(null);
    try {
      const cached = await cacheArtFromFile(
        sourcePath,
        ART_PREVIEW_KEY,
        crop,
        maxEdge,
      );
      setArtSourcePath(sourcePath);
      setArtCrop(crop);
      setArtMaxEdge(maxEdge);
      setSelectedCoverUrl(null);
      setSelectedCoverPreviewSrc(null);
      // The preview path is reused, so drop any URL cached for the last image.
      refreshArtDisplay([cached]);
      setPendingArtPath(cached);
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      setSaveError(message);
    }
  };

  const closeCropModal = () => {
    cropFetchRef.current += 1;
    setCropModalSourcePath(null);
    setCropInitial(null);
    setCropInitialMaxEdge(null);
    setCropFromFetch(false);
  };

  const handleCropCancel = () => {
    const source = cropFromFetch ? cropModalSourcePath : null;
    closeCropModal();
    // Keep the full-quality cover the user picked, uncropped.
    if (source) void applyArtPath(source);
  };

  const handleCropApply = async (crop: ImageCrop, maxEdge: number | null) => {
    const source = cropModalSourcePath;
    if (!source) return;
    setCropApplying(true);
    try {
      await applyArtPath(source, crop, maxEdge);
    } finally {
      setCropApplying(false);
      closeCropModal();
    }
  };

  // Re-crop from the original source when there is one, so the previous crop
  // can be adjusted. A fetched cover that is not on disk yet is staged first.
  const handleEditArt = async () => {
    setSaveError(null);
    if (selectedCoverUrl) {
      setPreparingEdit(true);
      try {
        const { path } = await cacheArtFromUrl(
          selectedCoverUrl,
          ART_DOWNLOAD_KEY,
        );
        setCropInitial(null);
        setCropInitialMaxEdge(null);
        setCropModalSourcePath(path);
      } catch (err) {
        setSaveError(err instanceof Error ? err.message : String(err));
      } finally {
        setPreparingEdit(false);
      }
    } else if (artSourcePath) {
      setCropInitial(artCrop);
      setCropInitialMaxEdge(artMaxEdge);
      setCropModalSourcePath(artSourcePath);
    } else if (pendingArtPath) {
      setCropInitial(null);
      setCropInitialMaxEdge(null);
      setCropModalSourcePath(pendingArtPath);
    }
  };

  const handleChangeArt = async () => {
    const path = await pickImageFile();
    if (path) setCropModalSourcePath(path);
  };

  const handleArtDrop = async (e: React.DragEvent) => {
    e.preventDefault();
    setArtDragOver(false);
    if (!referenceTrack) return;

    const file = e.dataTransfer.files[0];
    if (!file || !file.type.startsWith("image/")) return;

    const path = (file as File & { path?: string }).path;
    if (path) {
      setCropModalSourcePath(path);
      return;
    }

    setSaveError(t("library:editor.dropArtFailed"));
  };

  useArtFileDrop(isOpen && !!referenceTrack, setCropModalSourcePath);

  const closeArtPicker = () => {
    artFetchGenRef.current += 1;
    cropFetchRef.current += 1;
    setLoadingCoverUrl(null);
    setArtPickerOpen(false);
    setFetchingArt(false);
    setCoverCandidates([]);
    setFetchMessage(null);
  };

  const handleFetchArt = async () => {
    if (!form) return;
    const gen = ++artFetchGenRef.current;
    setArtPickerOpen(true);
    setFetchingArt(true);
    setFetchMessage(null);
    setCoverCandidates([]);
    setSaveError(null);
    try {
      const primaryArtist =
        parseArtistField(form.artist)[0] ??
        parseArtistField(form.albumArtist)[0] ??
        form.artist;
      const releaseMbid = sharedString(tracks, (t) => t.releaseMbid ?? "");
      const candidates = await fetchCoverArtCandidates({
        artist: primaryArtist,
        album: form.album,
        releaseMbid: releaseMbid || null,
      });
      if (gen !== artFetchGenRef.current) return;
      if (candidates.length === 0) {
        setFetchMessage(t("library:editor.noArtResults"));
      } else {
        await preloadCoverArtThumbs(candidates);
        if (gen !== artFetchGenRef.current) return;
        setCoverCandidates(candidates);
      }
    } catch {
      if (gen !== artFetchGenRef.current) return;
      setFetchMessage(t("library:editor.artPicker.fetchFailed"));
    } finally {
      if (gen === artFetchGenRef.current) setFetchingArt(false);
    }
  };

  const handleSelectCover = async (url: string) => {
    setSaveError(null);
    setArtSourcePath(null);
    setArtCrop(null);
    setArtMaxEdge(null);
    if (!referenceTrack) {
      setArtPickerOpen(false);
      setCoverCandidates([]);
      setFetchMessage(null);
      setSelectedCoverUrl(url);
      setSelectedCoverPreviewSrc(
        previewSrcForFetchedCover(url, coverCandidates),
      );
      return;
    }
    // Stage the full-quality cover while the picker shows a spinner on the
    // chosen thumbnail, then crop it. The art behind the dialogs stays put until
    // they close, so nothing flashes.
    const token = ++cropFetchRef.current;
    setLoadingCoverUrl(url);
    try {
      const { path } = await cacheArtFromUrl(url, ART_DOWNLOAD_KEY);
      if (token !== cropFetchRef.current) return;
      setLoadingCoverUrl(null);
      setArtPickerOpen(false);
      setCoverCandidates([]);
      setFetchMessage(null);
      setCropFromFetch(true);
      setCropModalSourcePath(path);
    } catch (err) {
      if (token !== cropFetchRef.current) return;
      setLoadingCoverUrl(null);
      setSaveError(err instanceof Error ? err.message : String(err));
    }
  };

  const resolveArtPathForTrack = async (
    track: Track,
  ): Promise<string | null> => {
    const cacheKey = `track-override:${track.filePath}`;
    if (selectedCoverUrl) {
      return (await cacheArtFromUrl(selectedCoverUrl, cacheKey)).path;
    }
    if (artSourcePath) {
      // The staged preview is already the baked result of the current source,
      // crop and size, so copy it instead of baking again.
      return cacheArtFromFile(
        pendingArtPath ?? artSourcePath,
        cacheKey,
        pendingArtPath ? null : artCrop,
        pendingArtPath ? null : artMaxEdge,
      );
    }
    return pendingArtPath;
  };

  const handleSave = async () => {
    if (!form || !originalForm || !hasChanges || tracks.length === 0) return;

    const writesTags = isBulk
      ? true
      : !trackEditorMetadataFormsEqual(form, originalForm) || artChanged;
    if (writesTags) {
      const confirmed = await useTagWriteConfirmStore
        .getState()
        .confirmTagWrite("track", tracks.length);
      if (!confirmed) return;
    }

    if (!isBulk && referenceTrack) {
      beginQuick();
      setSaveError(null);
      try {
        const metadataDirty =
          !trackEditorMetadataFormsEqual(form, originalForm) || artChanged;
        const ratingDirty = form.rating !== originalForm.rating;

        let artPath = pendingArtPath;
        if (selectedCoverUrl) {
          artPath = (
            await cacheArtFromUrl(
              selectedCoverUrl,
              `track-override:${referenceTrack.filePath}`,
            )
          ).path;
        }

        let updated = referenceTrack;
        if (metadataDirty) {
          const recordingOverride = await rematchRecordingFromCachedRelease({
            releaseMbid: referenceTrack.releaseMbid,
            discNumberForm: form.discNumber,
            trackNumberForm: form.trackNumber,
            numbersChanged:
              form.trackNumber !== originalForm.trackNumber ||
              form.discNumber !== originalForm.discNumber,
          });
          const metadata = buildTrackMetadataFromForm(
            referenceTrack,
            form,
            originalForm,
            artPath,
            artChanged,
            recordingOverride,
          );
          updated = await writeTrackMetadata(
            referenceTrack.id,
            referenceTrack.filePath,
            metadata,
          );
          if (metadata.lyricsChanged) {
            notifyTrackLyricsUpdated(referenceTrack.id);
            const attemptId = pendingLyricsAttemptIdRef.current;
            if (attemptId != null && form.lyricsSource === "lrclib") {
              void recordLyricsAttempt(referenceTrack.id, attemptId).catch(
                () => {},
              );
            }
          }
          pendingLyricsAttemptIdRef.current = null;
        }
        if (ratingDirty) {
          const rating = await setTrackRating(referenceTrack.id, form.rating);
          updated = { ...updated, rating };
        }
        updateTrackInLibrary(updated);
        closeTrackEditor();
      } catch (err) {
        setSaveError(describeSourceError(err));
      } finally {
        finish();
      }
      return;
    }

    begin(tracks.length);
    setSaveError(null);

    const updated: Track[] = [];
    const missingTracks: Track[] = [];
    const errors: string[] = [];
    let cancelled = false;

    const noteMissing = (track: Track) => {
      missingTracks.push(track);
      errors.push(missingFileErrorDetail(track));
    };

    try {
      for (let i = 0; i < tracks.length; i++) {
        if (isCancelled()) {
          cancelled = true;
          break;
        }

        const track = tracks[i];
        setProgress(i + 1, tracks.length);

        if (await discoverTrackFileMissing(track)) {
          noteMissing(track);
          continue;
        }

        try {
          const artPath = artChanged
            ? await resolveArtPathForTrack(track)
            : track.artPath;
          const recordingOverride = await rematchRecordingFromCachedRelease({
            releaseMbid: track.releaseMbid,
            discNumberForm: form.discNumber,
            trackNumberForm: form.trackNumber,
            numbersChanged:
              form.trackNumber !== originalForm.trackNumber ||
              form.discNumber !== originalForm.discNumber,
          });
          const metadata = buildTrackMetadataFromForm(
            track,
            form,
            originalForm,
            artPath,
            artChanged,
            recordingOverride,
          );
          const saved = await writeTrackMetadata(
            track.id,
            track.filePath,
            metadata,
          );
          if (metadata.lyricsChanged) {
            notifyTrackLyricsUpdated(track.id);
          }
          updated.push(saved);
        } catch (err) {
          if (isMissingFileError(err)) {
            noteMissing(track);
          } else {
            errors.push(`${track.title}: ${describeSourceError(err)}`);
          }
        }
      }

      const libraryUpdates = [
        ...updated,
        ...missingTracks.map((track) => withTrackMissingFile(track, true)),
      ];
      if (libraryUpdates.length > 0) {
        updateTracksInLibrary(libraryUpdates);
        if (artChanged) {
          refreshArtDisplay([
            originalArtPath,
            ...updated.map((track) => track.artPath),
          ]);
        }
      }

      if (cancelled) {
        setSaveError(
          t("library:editor.saveCancelled", {
            updated: updated.length,
            total: tracks.length,
          }),
        );
        return;
      }

      if (errors.length > 0) {
        showBulkTrackMetadataSaveToast({
          total: tracks.length,
          updated: updated.length,
          errors,
        });
      }

      if (updated.length > 0) {
        if (errors.length === 0) showTagWriteSavedToast(updated.length);
        closeTrackEditor();
      }
    } finally {
      finish();
    }
  };

  const displayArtSrc = useAssetUrl(selectedCoverUrl ? null : pendingArtPath);
  const previewSrc = selectedCoverPreviewSrc ?? displayArtSrc;

  const saveLabel = bulkSaveLabel(saving, saveProgress, t);

  const discardDescription = isBulk
    ? t("library:editor.discardBulk", { count: tracks.length })
    : t("library:editor.discardSingle");

  const identityTitle = form?.title.trim() || t("common:untitled");
  const identitySubtitle = [
    form ? parseArtistField(form.artist).join(", ") : "",
    form?.album.trim() ?? "",
  ]
    .filter(Boolean)
    .join(" · ");

  return (
    <Modal
      open={isOpen}
      onClose={handleBackdropClick}
      dismissible={!saving && !artPickerOpen}
      size="editor"
      fitContent
      panelClassName="track-editor-modal"
      panelRef={dialogRef}
      labelledBy="track-editor-title"
    >
      {isOpen && form && (
        <>
          <div className="track-editor-modal__content track-editor-modal__content--tabbed">
            <div
              className="track-editor-modal__main"
              inert={discardPrompt || saving || undefined}
            >
              <ModalHeader
                className={isBulk ? undefined : "track-editor__identity-header"}
              >
                {isBulk ? (
                  <ModalHeaderMain>
                    <ModalTitle id="track-editor-title">
                      {t("library:editor.editTracks", { count: tracks.length })}
                    </ModalTitle>
                    <ModalDescription>
                      {t("library:editor.editTracksDescription", {
                        count: tracks.length,
                      })}
                    </ModalDescription>
                  </ModalHeaderMain>
                ) : (
                  <div className="track-editor__identity">
                    <div className="track-editor__identity-art" aria-hidden>
                      {previewSrc ? (
                        <img
                          src={previewSrc}
                          alt=""
                          className="track-editor__identity-art-img"
                        />
                      ) : (
                        <EntityArt
                          artPath={null}
                          className="track-editor__identity-art-placeholder"
                        />
                      )}
                    </div>
                    <ModalHeaderMain className="track-editor__identity-meta">
                      <ModalTitle
                        id="track-editor-title"
                        className="track-editor__identity-title"
                      >
                        {identityTitle}
                      </ModalTitle>
                      {identitySubtitle ? (
                        <p className="track-editor__identity-subtitle">
                          {identitySubtitle}
                        </p>
                      ) : null}
                    </ModalHeaderMain>
                  </div>
                )}
              </ModalHeader>

              <Tabs
                value={activeTab}
                onChange={(tab) => setActiveTab(tab as TrackEditorTab)}
                className="track-editor__tabs"
                variant="underline"
              >
                <TabList
                  fade
                  aria-label={t("library:editor.tabsAria")}
                  className="track-editor__tab-bar"
                >
                  <Tab value="details">{t("library:editor.tabDetails")}</Tab>
                  <Tab value="art">{t("library:editor.tabArt")}</Tab>
                  <Tab value="lyrics">{t("library:editor.tabLyrics")}</Tab>
                  <Tab value="musicbrainz">
                    {t("library:editor.tabMusicBrainz")}
                  </Tab>
                  {!isBulk ? (
                    <Tab value="file">{t("library:editor.tabFile")}</Tab>
                  ) : null}
                </TabList>

                <ModalBody className="track-editor__tab-body">
                  <div className="track-editor__tab-stage">
                    <TabPanel
                      value="details"
                      className="track-editor__tab-panel"
                    >
                      <fieldset className="track-editor__fieldset">
                        <TrackEditorDetailsTab
                          form={form}
                          tracks={tracks}
                          isBulk={isBulk}
                          onFieldChange={setField}
                          onRatingChange={setRating}
                          artistSuggestions={artistSuggestions}
                          genreSuggestions={genreSuggestions}
                          albumSuggestions={albumSuggestions}
                        />
                      </fieldset>
                    </TabPanel>

                    <TabPanel value="art" className="track-editor__tab-panel">
                      <fieldset className="track-editor__fieldset">
                        <AlbumEditorArtTab
                          previewSrc={previewSrc}
                          artDragOver={artDragOver}
                          fetchingArt={fetchingArt || preparingEdit}
                          onArtDragOver={setArtDragOver}
                          onArtDrop={(e) => void handleArtDrop(e)}
                          onChangeArt={() => void handleChangeArt()}
                          onFetchArt={() => void handleFetchArt()}
                          onEditArt={() => void handleEditArt()}
                        />
                      </fieldset>
                    </TabPanel>

                    <TabPanel
                      value="lyrics"
                      className="track-editor__tab-panel track-editor__tab-panel--lyrics"
                    >
                      <fieldset className="track-editor__fieldset">
                        <TrackEditorLyricsTab
                          value={form.lyrics}
                          syncedLines={form.lyricsSyncedLines}
                          instrumental={form.lyricsInstrumental}
                          bulk={isBulk}
                          instrumentalMixed={isLyricsInstrumentalMixed(tracks)}
                          fetchingLyrics={
                            !isBulk &&
                            (lyricsFetchPending || searchingLyricsOptions)
                          }
                          fetchFeedback={isBulk ? null : lyricsFetchFeedback}
                          onFetchLyrics={() => void handleFetchLyrics()}
                          onChooseLyrics={() => void handleChooseLyrics()}
                          onInstrumentalChange={setLyricsInstrumental}
                          onChange={setLyrics}
                        />
                      </fieldset>
                    </TabPanel>

                    <TabPanel
                      value="musicbrainz"
                      className="track-editor__tab-panel"
                      keepMounted
                    >
                      <MusicBrainzEditorTab
                        kind="recording"
                        assignment="derived"
                        mbid={form.recordingMbid}
                        mixed={isTrackEditorFieldMixed(tracks, "recordingMbid")}
                        hasAlbum={Boolean(form.album.trim())}
                        albumTitle={form.album.trim()}
                        hasAlbumRelease={albumHasRelease}
                        derivedEmptyKind={derivedEmptyKind ?? undefined}
                        onSearchAlbumRelease={() => {
                          const track = referenceTrack ?? tracks[0];
                          if (track == null || !form.album.trim()) return;
                          const key = albumKeyForTrack(groups, track.id);
                          if (key == null) return;
                          openAlbumEditor(key, {
                            tab: "musicbrainz",
                            autoOpenMbSearch:
                              derivedEmptyKind !== "releaseCacheMiss",
                          });
                        }}
                      />
                    </TabPanel>

                    {!isBulk && referenceTrack ? (
                      <TabPanel
                        value="file"
                        className="track-editor__tab-panel"
                      >
                        <TrackEditorFileTab
                          track={referenceTrack}
                          updateTrackInLibrary={updateTrackInLibrary}
                        />
                      </TabPanel>
                    ) : null}
                  </div>

                  {saveError ? (
                    <p className="track-editor__error" role="alert">
                      {saveError}
                    </p>
                  ) : null}
                </ModalBody>
              </Tabs>
            </div>

            <ModalFooter
              fade
              inert={discardPrompt || undefined}
              {...footerCancel}
            >
              <EditorSaveButton
                saving={saving}
                label={saveLabel}
                onClick={() => void handleSave()}
                disabled={!hasChanges || saving || discardPrompt}
              />
            </ModalFooter>
          </div>

          <EditorDiscardOverlay
            open={discardPrompt}
            description={discardDescription}
            onKeepEditing={dismissDiscardPrompt}
            onDiscard={closeTrackEditor}
          />

          <AlbumArtPicker
            open={artPickerOpen}
            artType="front"
            subtitle={[
              form.albumArtist.trim() ||
                parseArtistField(form.artist).join(", "),
              form.album.trim(),
            ]
              .filter(Boolean)
              .join(" • ")}
            candidates={coverCandidates}
            selectedUrl={selectedCoverUrl}
            loadingUrl={loadingCoverUrl}
            fetching={fetchingArt}
            fetchMessage={fetchMessage}
            onSelect={handleSelectCover}
            onClose={closeArtPicker}
          />

          <LyricsCandidatePicker
            open={lyricsCandidates.length > 0}
            candidates={lyricsCandidates}
            libraryTrack={lyricsLibraryTrack}
            trackId={referenceTrack?.id}
            onSelect={handleSelectLyricsCandidate}
            onClose={handleDismissLyricsCandidates}
          />
        </>
      )}
      <ImageCropModal
        open={cropModalSourcePath != null}
        filePath={cropModalSourcePath}
        busy={cropApplying}
        aspect={1}
        initialCrop={cropInitial}
        initialMaxEdge={cropInitialMaxEdge}
        showSizeOptions
        onApply={handleCropApply}
        onClose={handleCropCancel}
      />
    </Modal>
  );
}
