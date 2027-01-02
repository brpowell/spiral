import { useEffect } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  CD_PLAYBACK_DAMAGED_EVENT,
  reportCdPlaybackDamage,
  type CdPlaybackDamagedPayload,
} from "@/lib/cd/cdPlaybackFailure";
import { BackgroundTasksIndicator } from "./components/BackgroundTasks/BackgroundTasksIndicator";
import { ImportDropZone } from "./components/import/ImportDropZone/ImportDropZone";
import { PlayerDock } from "./components/PlayerDock/PlayerDock";
import { AlbumEditor } from "./components/AlbumEditor/AlbumEditor";
import { ArtistEditor } from "./components/ArtistEditor/ArtistEditor";
import { GenreEditor } from "./components/GenreEditor/GenreEditor";
import { CdAlbumEditor } from "./components/cd/CdAlbumEditor/CdAlbumEditor";
import { CdTrackEditor } from "./components/cd/CdTrackEditor/CdTrackEditor";
import { TrackEditor } from "./components/TrackEditor/TrackEditor";
import { TagWriteConfirmDialog } from "./components/TagWriteConfirmDialog/TagWriteConfirmDialog";
import { LyricsReviewQueue } from "./components/LyricsReviewQueue/LyricsReviewQueue";
import { MainContent } from "./components/layout/MainContent";
import { Sidebar } from "./components/layout/Sidebar";
import { ImportChoiceModal } from "./components/import/ImportChoiceModal/ImportChoiceModal";
import { ImportDedupeModal } from "./components/import/ImportDedupeModal/ImportDedupeModal";
import { ConvertConfirmModal } from "./components/ConvertConfirmModal/ConvertConfirmModal";
import { CdBurnCancelDialog } from "./components/cd/CdBurnCancelDialog/CdBurnCancelDialog";
import { CdBurnQuitDialog } from "./components/cd/CdBurnQuitDialog/CdBurnQuitDialog";
import { CdImportCancelDialog } from "./components/cd/CdImportCancelDialog/CdImportCancelDialog";
import { CdMetadataPicker } from "./components/cd/CdMetadataPicker/CdMetadataPicker";
import { CdMusicBrainzFetchModal } from "./components/cd/CdMusicBrainzFetchModal/CdMusicBrainzFetchModal";
import { PlaylistEditorModal } from "./components/PlaylistEditorModal/PlaylistEditorModal";
import { PreferencesModal } from "./components/PreferencesModal/PreferencesModal";
import { CrashReportModal } from "./components/ActivityLogs/CrashReportModal";
import { WhatsNewModal } from "./components/WhatsNewModal/WhatsNewModal";
import { Onboarding } from "./components/Onboarding/Onboarding";
import { CustomWindowFrame } from "./components/WindowChrome/CustomWindowFrame";
import { useStartupCrashReport } from "./hooks/useStartupCrashReport";
import { usePlaylistStore } from "./store/usePlaylistStore";
import { useArtistImageStore } from "./store/useArtistImageStore";
import { useGenreBackgroundStore } from "./store/useGenreBackgroundStore";
import { setupAppMenu, type AppMenuHandlers } from "./lib/windows/appMenu";
import { useDevicesAvailable } from "./store/useDevicesAvailableStore";
import {
  closeConnectDevice,
  openConnectDevice,
  useConnectDeviceStore,
} from "./store/useConnectDeviceStore";
import { refreshPairedDevices } from "./store/usePairedDevicesStore";
import { ConnectDeviceDialog } from "./components/ConnectDeviceDialog/ConnectDeviceDialog";
import { resetOnboardingCompleted } from "./lib/onboardingPreferences";
import { toggleStubLocaleAndReload } from "./lib/i18n/appLocale";
import { t } from "./lib/i18n/i18n";
import { fetchMissingLyrics } from "./lib/lyrics/fetchMissingLyrics";
import { refreshLibraryMetadata } from "./lib/refreshLibraryMetadata";
import {
  openSkinMode,
  quitApplication,
} from "./lib/skin/modeWindow/skinModeWindow";
import { openActivityLogsWindow } from "./lib/windows/activityLogsWindow";
import {
  openAppearanceWindow,
  ITEM_UPDATES_CHANGED_EVENT,
} from "./lib/windows/appearanceWindow";
import { openAboutWindow } from "./lib/windows/aboutWindow";
import { startDeviceListens } from "@/lib/devices/deviceListens";
import { startDeviceSyncToasts } from "./lib/devices/deviceSyncToast";
import { startSourceScanTracking } from "./lib/files/sourceScanTracker";
import { LIBRARY_TRACKS_CHANGED_EVENT } from "./lib/tauri";
import { useSourcesStore } from "./store/useSourcesStore";
import { openEqualizerWindow } from "./lib/equalizer/equalizerWindow";
import { toggleToastLabWindow } from "./lib/toast/toastLabWindow";
import { reloadLinkedItemsWithRefresh } from "./lib/items/itemActions";
import { usesCustomWindowChrome } from "./lib/windows/windowChrome";
import { useCdBurnMonitor } from "./hooks/useCdBurnMonitor";
import { useCdMonitor } from "./hooks/useCdMonitor";
import { useMediaHotkeys } from "./hooks/useMediaHotkeys";
import { loadTrackListPreferences } from "./components/TrackList/trackListPreferences";
import { usePlaybackSessionPersistence } from "./hooks/usePlaybackSessionPersistence";
import { useMediaSessionSync } from "./hooks/useMediaSessionSync";
import { useVisualizerDataProvider } from "./hooks/useVisualizerDataProvider";
import { useLibrarySettingsStore } from "./store/useLibrarySettingsStore";
import { useOnboardingStore } from "./store/useOnboardingStore";
import { usePlayerStore } from "./store/usePlayerStore";
import { useUpdaterStore } from "./store/useUpdaterStore";
import { useItemUpdatesStore } from "./store/useItemUpdatesStore";
import type { ItemUpdate } from "./types/itemRegistry";
import { startLibraryGroupingSync } from "./lib/grouping/libraryGroupingSync";
import { scheduleDesignCoverBackfill } from "./lib/playlists/designCoverBackfill";
import { devCdBurner } from "./lib/cd/devCdBurner";
import "./App.css";

const showCustomWindowChrome = usesCustomWindowChrome();

function App() {
  const loadLibrary = usePlayerStore((s) => s.loadLibrary);
  const loadPlaylists = usePlaylistStore((s) => s.loadPlaylists);
  const loadArtistImages = useArtistImageStore((s) => s.loadArtistImages);
  const openPlaylistEditor = usePlaylistStore((s) => s.openPlaylistEditor);
  const addToLibrary = usePlayerStore((s) => s.addToLibrary);
  const loadSettings = useLibrarySettingsStore((s) => s.loadSettings);
  const setPreferencesOpen = useLibrarySettingsStore(
    (s) => s.setPreferencesOpen,
  );
  const devicesAvailable = useDevicesAvailable();
  const connectDeviceOpen = useConnectDeviceStore((s) => s.open);
  const applyAutomaticChecksEnabled = useUpdaterStore(
    (s) => s.applyAutomaticChecksEnabled,
  );
  const startAutomaticUpdateChecks = useUpdaterStore(
    (s) => s.startAutomaticUpdateChecks,
  );
  const applyAutomaticItemChecksEnabled = useItemUpdatesStore(
    (s) => s.applyAutomaticItemChecksEnabled,
  );
  const startAutomaticItemUpdateChecks = useItemUpdatesStore(
    (s) => s.startAutomaticItemUpdateChecks,
  );
  const {
    open: crashModalOpen,
    report: crashReport,
    crashReportId,
    dismiss: dismissCrashReport,
  } = useStartupCrashReport();

  const onboardingOpen = useOnboardingStore((s) => s.open);

  useMediaHotkeys();
  useCdMonitor();
  useCdBurnMonitor();
  usePlaybackSessionPersistence();
  useVisualizerDataProvider();
  useMediaSessionSync();

  const menuHandlers: AppMenuHandlers = {
    addToLibrary: () => {
      void addToLibrary();
    },
    refreshLibraryMetadata: () => {
      void refreshLibraryMetadata();
    },
    fetchMissingLyrics: () => {
      fetchMissingLyrics();
    },
    newPlaylist: () => openPlaylistEditor("new"),
    ...(devicesAvailable ? { connectDevice: openConnectDevice } : {}),
    openPreferences: () => setPreferencesOpen(true),
    checkForUpdates: () => {
      void useUpdaterStore.getState().checkForUpdates({ reason: "manual" });
    },
    openAbout: () => {
      void openAboutWindow();
    },
    openSkinMode: () => {
      void openSkinMode();
    },
    openAppearance: () => {
      void openAppearanceWindow();
    },
    openEqualizer: () => {
      void openEqualizerWindow();
    },
    openActivityLogs: () => {
      void openActivityLogsWindow();
    },
    reloadLinkedPacks: () => {
      void reloadLinkedItemsWithRefresh();
    },
    quit: () => {
      void quitApplication();
    },
    ...(import.meta.env.DEV
      ? {
          toggleToastLab: () => {
            void toggleToastLabWindow();
          },
          toggleSoundLab: () => {
            void import("./lib/windows/soundLabWindow").then((mod) =>
              mod.toggleSoundLabWindow(),
            );
          },
          toggleIconLab: () => {
            void import("./lib/windows/iconLabWindow").then((mod) =>
              mod.toggleIconLabWindow(),
            );
          },
          simulateMockUpdate: () => {
            useUpdaterStore.getState().simulateMockUpdate();
          },
          resetOnboarding: () => {
            resetOnboardingCompleted();
            window.location.reload();
          },
          toggleStubLocale: () => {
            toggleStubLocaleAndReload();
          },
          cdBurner: devCdBurner,
        }
      : {}),
  };

  useEffect(() => {
    let cancelled = false;
    let stopAutomaticChecks: (() => void) | undefined;
    let stopAutomaticPackChecks: (() => void) | undefined;

    void loadSettings().then((settings) => {
      if (cancelled) return;
      applyAutomaticChecksEnabled(settings.automaticUpdateChecksEnabled);
      applyAutomaticItemChecksEnabled(
        settings.automaticItemUpdateChecksEnabled,
      );
      stopAutomaticChecks = startAutomaticUpdateChecks();
      stopAutomaticPackChecks = startAutomaticItemUpdateChecks();
    });
    void loadTrackListPreferences();
    const stopLibraryGrouping = startLibraryGroupingSync();
    loadLibrary();
    void loadPlaylists();
    const stopDesignCoverBackfill = scheduleDesignCoverBackfill();
    void loadArtistImages();
    void useGenreBackgroundStore.getState().load();

    return () => {
      cancelled = true;
      stopAutomaticChecks?.();
      stopAutomaticPackChecks?.();
      stopLibraryGrouping();
      stopDesignCoverBackfill();
    };
  }, [
    loadLibrary,
    loadSettings,
    loadPlaylists,
    loadArtistImages,
    applyAutomaticChecksEnabled,
    startAutomaticUpdateChecks,
    applyAutomaticItemChecksEnabled,
    startAutomaticItemUpdateChecks,
  ]);

  useEffect(() => {
    let cancelled = false;
    let unlisten: (() => void) | undefined;
    void useSourcesStore.getState().loadSources();
    void listen(LIBRARY_TRACKS_CHANGED_EVENT, () => {
      void usePlayerStore.getState().loadLibrary({ preservePlayback: true });
      void useSourcesStore.getState().loadSources();
    }).then((fn) => {
      if (cancelled) fn();
      else unlisten = fn;
    });
    const stopScanTracking = startSourceScanTracking();
    return () => {
      cancelled = true;
      unlisten?.();
      stopScanTracking();
    };
  }, []);

  useEffect(() => {
    if (devicesAvailable) return startDeviceSyncToasts();
  }, [devicesAvailable]);

  useEffect(() => {
    if (devicesAvailable) return startDeviceListens();
  }, [devicesAvailable]);

  useEffect(() => {
    let cancelled = false;
    let unlisten: (() => void) | undefined;
    void listen<CdPlaybackDamagedPayload>(
      CD_PLAYBACK_DAMAGED_EVENT,
      (event) => {
        reportCdPlaybackDamage(event.payload);
      },
    ).then((fn) => {
      if (cancelled) fn();
      else unlisten = fn;
    });
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, []);

  useEffect(() => {
    let cancelled = false;
    let unlisten: (() => void) | undefined;
    void listen<ItemUpdate[]>(ITEM_UPDATES_CHANGED_EVENT, (event) => {
      useItemUpdatesStore.getState().applyPendingUpdates(event.payload ?? []);
    }).then((fn) => {
      if (cancelled) fn();
      else unlisten = fn;
    });
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, []);

  useEffect(() => {
    if (showCustomWindowChrome) return;
    void setupAppMenu(menuHandlers, onboardingOpen);
    // menuHandlers is a fresh object each render; store actions in the dep list
    // are stable and cover the callbacks that actually change.
    // eslint-disable-next-line react-hooks/exhaustive-deps -- avoid rebinding the native menu every render
  }, [
    addToLibrary,
    openPlaylistEditor,
    setPreferencesOpen,
    devicesAvailable,
    onboardingOpen,
  ]);

  // Native setAsAppMenu accelerators don't apply under custom chrome.
  useEffect(() => {
    if (!showCustomWindowChrome) return;

    const onKeyDown = (e: KeyboardEvent) => {
      if (!(e.ctrlKey || e.metaKey)) return;
      const key = e.key.toLowerCase();
      const onboarding = useOnboardingStore.getState().open;

      if (key === "," && !e.altKey && !e.shiftKey) {
        e.preventDefault();
        if (!onboarding) setPreferencesOpen(true);
        return;
      }
      if (key === "l" && e.shiftKey && !e.altKey) {
        e.preventDefault();
        void openActivityLogsWindow();
        return;
      }
      if (import.meta.env.DEV && key === "t" && e.shiftKey && !e.altKey) {
        e.preventDefault();
        void toggleToastLabWindow();
        return;
      }
      if (import.meta.env.DEV && key === "s" && e.altKey && !e.shiftKey) {
        e.preventDefault();
        void import("./lib/windows/soundLabWindow").then((mod) =>
          mod.toggleSoundLabWindow(),
        );
        return;
      }
      if (import.meta.env.DEV && key === "l" && e.altKey && !e.shiftKey) {
        e.preventDefault();
        void import("./lib/windows/iconLabWindow").then((mod) =>
          mod.toggleIconLabWindow(),
        );
        return;
      }
      if (import.meta.env.DEV && key === "b" && e.altKey && !e.shiftKey) {
        e.preventDefault();
        void devCdBurner.insertBlankCd();
        return;
      }
      if (key === "r" && e.altKey && !e.shiftKey) {
        e.preventDefault();
        if (!onboarding) void reloadLinkedItemsWithRefresh();
      }
    };

    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [setPreferencesOpen]);

  return (
    <CustomWindowFrame
      title={t("menus:app.name")}
      handlers={menuHandlers}
      showTitle={false}
      className="app"
    >
      <header className="app-header">
        <PlayerDock />
      </header>

      <div className="app-body">
        <Sidebar />
        <MainContent />
      </div>

      <TrackEditor />
      <LyricsReviewQueue />
      <CdTrackEditor />
      <AlbumEditor />
      <CdAlbumEditor />
      <ArtistEditor />
      <GenreEditor />
      <PlaylistEditorModal />
      <ImportDropZone />
      <PreferencesModal />
      {devicesAvailable ? (
        <ConnectDeviceDialog
          open={connectDeviceOpen}
          onClose={closeConnectDevice}
          onDevicesChanged={() => void refreshPairedDevices()}
        />
      ) : null}
      <ImportChoiceModal />
      <ImportDedupeModal />
      <ConvertConfirmModal />
      <TagWriteConfirmDialog />
      <CdMusicBrainzFetchModal />
      <CdMetadataPicker />
      <CdImportCancelDialog />
      <CdBurnCancelDialog />
      <CdBurnQuitDialog />
      <CrashReportModal
        open={crashModalOpen}
        report={crashReport}
        crashReportId={crashReportId}
        onDismiss={dismissCrashReport}
      />
      <WhatsNewModal />
      <Onboarding />
      <BackgroundTasksIndicator />
    </CustomWindowFrame>
  );
}

export default App;
