import {
  useCallback,
  useEffect,
  useId,
  useRef,
  useState,
  type RefObject,
} from "react";
import { useTranslation } from "react-i18next";
import { listen } from "@tauri-apps/api/event";
import { AlertConfirmation } from "@/components/common/AlertConfirmation/AlertConfirmation";
import { Badge } from "@/components/common/Badge/Badge";
import { Button } from "@/components/common/Button/Button";
import { Checkbox } from "@/components/common/Checkbox/Checkbox";
import {
  Field,
  FieldContent,
  FieldDescription,
  FieldLabel,
} from "@/components/common/Field/Field";
import { Switch } from "@/components/common/Switch/Switch";
import { Tab, TabList, TabPanel, Tabs } from "@/components/common/Tabs/Tabs";
import { useTrackListVirtualizer } from "@/components/TrackList/useTrackListVirtualizer";
import {
  canRemoveTrack,
  canSendTrack,
  DOWNLOAD_STATUSES,
  formatStorageSize,
} from "@/lib/devices/downloads";
import { describeDevicesCommandError } from "@/lib/devices/libraryHost";
import {
  editDeviceDownloads,
  getDeviceDownloads,
  LIBRARY_HOST_DOWNLOADS_EVENT,
} from "@/lib/tauri";
import type {
  DeviceDownloads as DeviceDownloadsPage,
  DownloadsEdit,
  DownloadTrack,
  PairedDevice,
  SwitchOnPreview,
  TrackDownloadStatus,
} from "@/types/libraryHost";
import "./DeviceDownloads.css";

/** Rows fetched at a time as the list scrolls. */
export const DOWNLOADS_PAGE_SIZE = 200;
const ROW_HEIGHT = 52;
/** The most pages one read asks for, as the host allows. */
const MAX_RANGES = 64;
/** Lets the list render rows before it is measured (and in tests). */
const INITIAL_RECT = { width: 800, height: 800 };

type Summary = Omit<DeviceDownloadsPage, "pages">;
type Filter = TrackDownloadStatus | "all";

/** A selected track: its status, and the page it was on. */
interface Selected {
  status: TrackDownloadStatus;
  page: number;
}

interface Loaded {
  summary: Summary;
  /** Rows by page index. */
  pages: ReadonlyMap<number, DownloadTrack[]>;
}

/**
 * The downloads part of a device's page: the auto-download switch and the
 * library with each track's status on the device, which the user filters,
 * sends tracks from and removes tracks from. Edits made while the device is
 * away show as queued or removing; a track shows as downloaded only once the
 * device reports it. Reloads whenever the host says a plan or held set
 * changed.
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
  const [filter, setFilter] = useState<Filter>("all");
  const [loaded, setLoaded] = useState<Loaded | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [prompt, setPrompt] = useState<"on" | "off" | null>(null);
  const [selected, setSelected] = useState<ReadonlyMap<string, Selected>>(
    new Map(),
  );

  // Bumped by each reload and filter change: an older answer is dropped.
  const generation = useRef(0);
  const requested = useRef(new Set<string>());
  const selectedRef = useRef(selected);
  selectedRef.current = selected;
  /** The first and last page on screen, as of the last render. */
  const visibleRef = useRef<[number, number]>([0, 0]);

  const status = filter === "all" ? null : filter;
  const fetchPages = useCallback(
    (pages: number[]) =>
      getDeviceDownloads(device.id, {
        status,
        ranges: pages.map((page) => ({
          offset: page * DOWNLOADS_PAGE_SIZE,
          limit: DOWNLOADS_PAGE_SIZE,
        })),
      }),
    [device.id, status],
  );

  /**
   * Fetches `pages` in one read and replaces every page with them; the rest
   * load again as they scroll into view.
   */
  const reload = useCallback(
    async (pages: number[]) => {
      const mine = ++generation.current;
      requested.current.clear();
      try {
        const answer = await fetchPages(pages);
        if (mine !== generation.current) return;
        // Null: the device was revoked, and the page closes itself.
        if (answer == null) return;
        const next = new Map<number, DownloadTrack[]>();
        answer.pages.forEach((page, i) => next.set(pages[i], page.tracks));
        setLoaded({
          summary: {
            auto: answer.auto,
            counts: answer.counts,
            total: answer.total,
            switchOn: answer.switchOn,
          },
          pages: next,
        });
        setError(null);
        // A selected track takes its new status, or leaves the selection
        // when it left the list (its status no longer matches the filter).
        const now = new Map<string, Selected>();
        for (const [page, rows] of next) {
          for (const row of rows) now.set(row.id, { status: row.status, page });
        }
        setSelected((current) => {
          if (current.size === 0) return current;
          const updated = new Map<string, Selected>();
          for (const id of current.keys()) {
            const found = now.get(id);
            if (found) updated.set(id, found);
          }
          return updated;
        });
      } catch (err) {
        if (mine === generation.current) {
          setError(describeDevicesCommandError(err));
        }
      }
    },
    [fetchPages],
  );

  /**
   * What a reload fetches: the pages on screen, then those holding selected
   * rows. Never none, so a reload always brings the list back.
   */
  const pagesToReload = () => {
    const [first, last] = visibleRef.current;
    const pages = new Set<number>();
    for (let page = first; page <= last; page++) pages.add(page);
    for (const { page } of selectedRef.current.values()) pages.add(page);
    return [...pages].slice(0, MAX_RANGES);
  };

  // A new device or filter starts from the top, with nothing selected.
  useEffect(() => {
    setSelected(new Map());
    setLoaded(
      (current) => current && { summary: current.summary, pages: new Map() },
    );
    void reload([0]);
  }, [reload]);

  // The phone reported, or another edit landed: reload what is shown.
  useEffect(() => {
    let active = true;
    const unlisten = listen(LIBRARY_HOST_DOWNLOADS_EVENT, () => {
      if (active) void reload(pagesToReload());
    });
    return () => {
      active = false;
      void unlisten.then((stop) => stop());
    };
  }, [reload]);

  const listRef = useRef<HTMLDivElement>(null);
  const total = loaded?.summary.total ?? 0;
  const virtualizer = useTrackListVirtualizer({
    enabled: true,
    count: total,
    listRef,
    bodyRef: listRef,
    scrollRef,
    estimateSize: ROW_HEIGHT,
    initialRect: INITIAL_RECT,
  });
  const items = virtualizer.getVirtualItems();
  const firstPage = Math.floor((items[0]?.index ?? 0) / DOWNLOADS_PAGE_SIZE);
  const lastPage = Math.floor(
    (items[items.length - 1]?.index ?? 0) / DOWNLOADS_PAGE_SIZE,
  );
  visibleRef.current = [firstPage, lastPage];

  // Fetch the pages scrolled into view.
  useEffect(() => {
    if (loaded == null) return;
    const mine = generation.current;
    for (let page = firstPage; page <= lastPage; page++) {
      const key = `${mine}:${page}`;
      if (loaded.pages.has(page) || requested.current.has(key)) continue;
      requested.current.add(key);
      void fetchPages([page])
        .then((answer) => {
          if (answer == null || mine !== generation.current) return;
          setLoaded(
            (current) =>
              current && {
                summary: { ...current.summary, total: answer.total },
                pages: new Map(current.pages).set(
                  page,
                  answer.pages[0]?.tracks ?? [],
                ),
              },
          );
        })
        .catch((err: unknown) => {
          if (mine === generation.current) {
            setError(describeDevicesCommandError(err));
          }
        });
    }
  }, [loaded, firstPage, lastPage, fetchPages]);

  const rowAt = (index: number): DownloadTrack | undefined =>
    loaded?.pages.get(Math.floor(index / DOWNLOADS_PAGE_SIZE))?.[
      index % DOWNLOADS_PAGE_SIZE
    ];

  const edit = async (change: DownloadsEdit) => {
    setBusy(true);
    setError(null);
    try {
      await editDeviceDownloads(device.id, change);
      setSelected(new Map());
      await reload(pagesToReload());
    } catch (err) {
      setError(describeDevicesCommandError(err));
    } finally {
      setBusy(false);
    }
  };

  const toggleRow = (row: DownloadTrack, index: number, on: boolean) => {
    setSelected((current) => {
      const next = new Map(current);
      const page = Math.floor(index / DOWNLOADS_PAGE_SIZE);
      if (on) next.set(row.id, { status: row.status, page });
      else next.delete(row.id);
      return next;
    });
  };

  const toSend = [...selected].filter(([, s]) => canSendTrack(s.status));
  const toRemove = [...selected].filter(([, s]) => canRemoveTrack(s.status));
  const summary = loaded?.summary;
  const counts = summary?.counts;
  const pending = (counts?.queued ?? 0) + (counts?.removing ?? 0) > 0;

  const list = (
    <div
      ref={listRef}
      className="device-downloads__list"
      role="list"
      aria-label={t("library:device.downloads.listLabel")}
      style={{ height: virtualizer.getTotalSize() }}
    >
      {items.map((item) => {
        const row = rowAt(item.index);
        return (
          <div
            key={item.key}
            role="listitem"
            className="device-downloads__row"
            style={{
              height: ROW_HEIGHT,
              transform: `translateY(${item.start - virtualizer.options.scrollMargin}px)`,
            }}
          >
            {row ? (
              <DownloadRow
                row={row}
                checked={selected.has(row.id)}
                onToggle={(on) => toggleRow(row, item.index, on)}
              />
            ) : null}
          </div>
        );
      })}
    </div>
  );

  return (
    <section className="device-downloads">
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

      {counts ? (
        <Tabs
          value={filter}
          onChange={(value) => setFilter(value as Filter)}
          variant="underline"
          className="device-downloads__filter"
        >
          <TabList aria-label={t("library:device.downloads.filterLabel")}>
            <Tab value="all" badge={sumCounts(counts)}>
              {t("library:device.downloads.all")}
            </Tab>
            {DOWNLOAD_STATUSES.map((s) => (
              <Tab key={s} value={s} badge={counts[s]}>
                {t(`library:device.downloads.status.${s}`)}
              </Tab>
            ))}
          </TabList>

          <div className="device-downloads__actions" aria-live="polite">
            {selected.size > 0 ? (
              <>
                <span className="device-downloads__selected">
                  {t("library:device.downloads.selected", {
                    count: selected.size,
                  })}
                </span>
                {toSend.length > 0 ? (
                  <Button
                    variant="primary"
                    disabled={busy}
                    onClick={() =>
                      void edit({
                        op: "pin",
                        trackIds: toSend.map(([id]) => id),
                      })
                    }
                  >
                    {t("library:device.downloads.send", {
                      count: toSend.length,
                    })}
                  </Button>
                ) : null}
                {toRemove.length > 0 ? (
                  <Button
                    variant="secondary"
                    disabled={busy}
                    onClick={() =>
                      void edit({
                        op: "exclude",
                        trackIds: toRemove.map(([id]) => id),
                      })
                    }
                  >
                    {t("library:device.downloads.remove", {
                      count: toRemove.length,
                    })}
                  </Button>
                ) : null}
                <Button variant="ghost" onClick={() => setSelected(new Map())}>
                  {t("library:device.downloads.clearSelection")}
                </Button>
              </>
            ) : pending ? (
              <span className="device-downloads__note">
                {t("library:device.downloads.pendingNote", {
                  name: device.name,
                })}
              </span>
            ) : null}
          </div>

          {(["all", ...DOWNLOAD_STATUSES] as const).map((value) => (
            <TabPanel key={value} value={value}>
              {total === 0 && loaded?.pages.size ? (
                <p className="device-downloads__empty">
                  {filter === "all"
                    ? t("library:device.downloads.empty")
                    : t("library:device.downloads.emptyFiltered")}
                </p>
              ) : (
                list
              )}
            </TabPanel>
          ))}
        </Tabs>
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

function sumCounts(counts: Record<TrackDownloadStatus, number>): number {
  return DOWNLOAD_STATUSES.reduce((sum, s) => sum + counts[s], 0);
}

function DownloadRow({
  row,
  checked,
  onToggle,
}: {
  row: DownloadTrack;
  checked: boolean;
  onToggle: (on: boolean) => void;
}) {
  const { t } = useTranslation("library");
  const title = row.title ?? t("library:device.downloads.deletedTrack");
  const byline = [row.artist ?? t("library:device.downloads.unknownArtist")]
    .concat(row.album ? [row.album] : [])
    .join(" · ");
  return (
    <>
      <Checkbox
        aria-label={t("library:device.downloads.select", { title })}
        checked={checked}
        // A deleted track is on its way off already.
        disabled={row.title == null}
        onChange={(e) => onToggle(e.target.checked)}
      />
      <div className="device-downloads__track">
        <span className="device-downloads__title">{title}</span>
        {row.title != null ? (
          <span className="device-downloads__byline">{byline}</span>
        ) : null}
      </div>
      <span className="device-downloads__size">
        {row.fileSize != null ? formatStorageSize(row.fileSize) : null}
      </span>
      <Badge
        className={`device-downloads__status device-downloads__status--${row.status}`}
        variant={row.status === "downloaded" ? "accent" : "neutral"}
      >
        {t(`library:device.downloads.status.${row.status}`)}
      </Badge>
    </>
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
