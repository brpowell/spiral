import {
  useCallback,
  useEffect,
  useId,
  useMemo,
  useState,
  type RefObject,
} from "react";
import { useTranslation } from "react-i18next";
import { listen } from "@tauri-apps/api/event";
import { AlertConfirmation } from "@/components/common/AlertConfirmation/AlertConfirmation";
import { Checkbox } from "@/components/common/Checkbox/Checkbox";
import {
  Field,
  FieldContent,
  FieldDescription,
  FieldLabel,
} from "@/components/common/Field/Field";
import { Switch } from "@/components/common/Switch/Switch";
import { TrackList } from "@/components/TrackList/TrackList";
import {
  compareTracks,
  nextSort,
  type SortState,
} from "@/components/TrackList/trackListSort";
import type { TrackListSortField } from "@/components/TrackList/types";
import { usePopularity } from "@/hooks/usePopularity";
import { isOnDevice } from "@/lib/devices/downloads";
import { describeDevicesCommandError } from "@/lib/devices/libraryHost";
import { formatStorageSize } from "@/lib/format/formatBytes";
import { POPULARITY_COLUMN_PROFILE } from "@/lib/popularity/profiles";
import { confirmAndApplyTrackRatings } from "@/lib/tracks/applyTrackRating";
import type { CanonicalRating } from "@/lib/tracks/trackRating";
import {
  editDeviceDownloads,
  getDeviceDownloads,
  LIBRARY_HOST_DOWNLOADS_EVENT,
} from "@/lib/tauri";
import { usePlayerStore } from "@/store/usePlayerStore";
import type {
  DeviceDownloads as DeviceDownloadsPage,
  DownloadsEdit,
  DownloadTrack,
  PairedDevice,
  SwitchOnPreview,
} from "@/types/libraryHost";
import type { Track, TrackId } from "@/types/track";
import "./DeviceDownloads.css";

/** Rows the host returns per range, and ranges per read, as it allows. */
const PAGE_SIZE = 1000;
const MAX_RANGES = 64;

type Summary = Omit<DeviceDownloadsPage, "pages">;

interface Loaded {
  summary: Summary;
  /** Every track with its status, in library order. */
  rows: DownloadTrack[];
}

/**
 * Every track with its status on the device: one read of 64,000 rows, then
 * more reads for a library bigger than that. Null for a revoked device.
 */
export async function readAllDownloads(
  deviceId: string,
): Promise<Loaded | null> {
  const rows: DownloadTrack[] = [];
  let offset = 0;
  for (;;) {
    const answer = await getDeviceDownloads(deviceId, {
      status: null,
      ranges: Array.from({ length: MAX_RANGES }, (_, i) => ({
        offset: offset + i * PAGE_SIZE,
        limit: PAGE_SIZE,
      })),
    });
    if (answer == null) return null;
    for (const page of answer.pages) rows.push(...page.tracks);
    offset += MAX_RANGES * PAGE_SIZE;
    if (offset >= answer.total) {
      const { pages: _pages, ...summary } = answer;
      return { summary, rows };
    }
  }
}

/**
 * The downloads part of a device's page: the auto-download switch, then the
 * library tracks on the device, in the standard track list. A track shows
 * once the device reports it. Reloads whenever the host says a plan or held
 * set changed.
 *
 * `scrollRef` is the page's scroll container, which the list virtualizes in.
 */
export function DeviceDownloads({
  device,
  scrollRef,
}: {
  device: PairedDevice;
  scrollRef: RefObject<HTMLElement | null>;
}) {
  const { t } = useTranslation("library");
  const switchId = useId();
  const [loaded, setLoaded] = useState<Loaded | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [prompt, setPrompt] = useState<"on" | "off" | null>(null);
  const [sort, setSort] = useState<SortState>(null);

  const library = usePlayerStore((s) => s.library);
  const currentTrackId = usePlayerStore((s) => s.currentTrackId);
  const playbackState = usePlayerStore((s) => s.playbackState);
  const selectedTrackIds = usePlayerStore((s) => s.selectedTrackIds);
  const selectTracksInList = usePlayerStore((s) => s.selectTracksInList);
  const playTracks = usePlayerStore((s) => s.playTracks);
  const updateTrackInLibrary = usePlayerStore((s) => s.updateTrackInLibrary);

  const reload = useCallback(async () => {
    try {
      const answer = await readAllDownloads(device.id);
      // Null: the device was revoked, and the page closes itself.
      if (answer == null) return;
      setLoaded(answer);
      setError(null);
    } catch (err) {
      setError(describeDevicesCommandError(err));
    }
  }, [device.id]);

  useEffect(() => {
    setLoaded(null);
    void reload();
  }, [reload]);

  // The phone reported, or another edit landed.
  useEffect(() => {
    let active = true;
    const unlisten = listen(LIBRARY_HOST_DOWNLOADS_EVENT, () => {
      if (active) void reload();
    });
    return () => {
      active = false;
      void unlisten.then((stop) => stop());
    };
  }, [reload]);

  const libraryById = useMemo(
    () => new Map(library.map((track) => [track.id, track])),
    [library],
  );

  // Library tracks only: one deleted from the library is on its way off.
  const onDevice = useMemo(
    () =>
      loaded?.rows.flatMap((row) => {
        const track = isOnDevice(row.status)
          ? libraryById.get(row.id)
          : undefined;
        return track ? [track] : [];
      }) ?? [],
    [loaded, libraryById],
  );

  const { scores: popularityScores } = usePopularity(
    POPULARITY_COLUMN_PROFILE,
    { enabled: sort?.field === "popularity" },
  );

  const tracks = useMemo(
    () =>
      sort
        ? [...onDevice].sort((a, b) =>
            compareTracks(a, b, sort.field, sort.dir, popularityScores),
          )
        : onDevice,
    [onDevice, sort, popularityScores],
  );
  const trackIds = useMemo(() => tracks.map((track) => track.id), [tracks]);

  const edit = async (change: DownloadsEdit) => {
    setBusy(true);
    setError(null);
    try {
      await editDeviceDownloads(device.id, change);
      await reload();
    } catch (err) {
      setError(describeDevicesCommandError(err));
    } finally {
      setBusy(false);
    }
  };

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

  const summary = loaded?.summary;

  return (
    <section className="device-downloads">
      <div className="device-downloads__controls">
        <Field orientation="horizontal">
          <Switch
            id={switchId}
            checked={summary?.auto ?? false}
            disabled={summary == null || busy}
            onChange={(e) => setPrompt(e.target.checked ? "on" : "off")}
          />
          <FieldContent>
            <FieldLabel htmlFor={switchId}>
              {t("library:device.downloads.auto")}
            </FieldLabel>
            <FieldDescription>
              {summary?.auto
                ? t("library:device.downloads.autoOnDescription")
                : t("library:device.downloads.autoOffDescription")}
            </FieldDescription>
          </FieldContent>
        </Field>

        {error ? (
          <p className="device-downloads__error" role="alert">
            {error}
          </p>
        ) : null}
      </div>

      {loaded ? (
        <div className="detail-view__tracks">
          <TrackList
            presetId="device"
            fillHeight={false}
            pageScrollRef={scrollRef}
            showAlbumArt
            tracks={tracks}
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

      {summary ? (
        <SwitchOnPrompt
          open={prompt === "on"}
          device={device}
          preview={summary.switchOn}
          onClose={() => setPrompt(null)}
          onConfirm={(clearExclusions) =>
            edit({ op: "switchOn", clearExclusions })
          }
        />
      ) : null}
      <AlertConfirmation
        open={prompt === "off"}
        onClose={() => setPrompt(null)}
        title={t("library:device.downloads.switchOff.title")}
        confirmLabel={t("library:device.downloads.switchOff.keep")}
        confirmVariant="primary"
        onConfirm={() => edit({ op: "switchOff", keep: true })}
        secondaryLabel={t("library:device.downloads.switchOff.removeAll")}
        secondaryVariant="danger"
        onSecondary={() => edit({ op: "switchOff", keep: false })}
      >
        <p>
          {t("library:device.downloads.switchOff.body", { name: device.name })}
        </p>
      </AlertConfirmation>
    </section>
  );
}

/**
 * "Download the whole library?": what will download, how big it is and the
 * device's free space, and the tracks the user removed earlier, which stay
 * off unless "Include them too" is checked.
 */
function SwitchOnPrompt({
  open,
  device,
  preview,
  onClose,
  onConfirm,
}: {
  open: boolean;
  device: PairedDevice;
  preview: SwitchOnPreview;
  onClose: () => void;
  onConfirm: (clearExclusions: boolean) => Promise<void>;
}) {
  const { t } = useTranslation("library");
  const [include, setInclude] = useState(false);
  useEffect(() => {
    if (open) setInclude(false);
  }, [open]);

  const tracks = include ? preview.tracksWithExcluded : preview.tracks;
  const bytes = include ? preview.bytesWithExcluded : preview.bytes;
  const free = device.freeBytes;

  return (
    <AlertConfirmation
      open={open}
      onClose={onClose}
      title={t("library:device.downloads.switchOn.title")}
      confirmLabel={t("library:device.downloads.switchOn.confirm")}
      confirmVariant="primary"
      onConfirm={() => onConfirm(include)}
    >
      <p>
        {tracks > 0
          ? t("library:device.downloads.switchOn.body", {
              count: tracks,
              size: formatStorageSize(bytes),
              name: device.name,
            })
          : t("library:device.downloads.switchOn.nothing", {
              name: device.name,
            })}{" "}
        {free != null
          ? t("library:device.downloads.switchOn.free", {
              free: formatStorageSize(free),
            })
          : null}
      </p>
      {free != null && bytes > free ? (
        <p className="device-downloads__warning">
          {t("library:device.downloads.switchOn.tooBig", { name: device.name })}
        </p>
      ) : null}
      {preview.excluded > 0 ? (
        <>
          <p>
            {t("library:device.downloads.switchOn.excluded", {
              count: preview.excluded,
            })}
          </p>
          <Checkbox
            checked={include}
            onChange={(e) => setInclude(e.target.checked)}
          >
            {t("library:device.downloads.switchOn.includeExcluded")}
          </Checkbox>
        </>
      ) : null}
    </AlertConfirmation>
  );
}
