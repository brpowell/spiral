import { useCallback, useMemo, type KeyboardEvent } from "react";
import { DragDropProvider, type DragEndEvent } from "@dnd-kit/react";
import { move } from "@dnd-kit/helpers";
import { useSortable } from "@dnd-kit/react/sortable";
import { Button } from "@/components/common/Button/Button";
import { TextInput } from "@/components/common/TextInput/TextInput";
import { IconClose, IconDisc2, IconGrip } from "@/components/icons";
import {
  burnDropTargetFromRows,
  burnGroupHasHeader,
  burnGroupRowId,
  burnLayout,
  burnListFits,
  burnRowIds,
  burnTrackCount,
  burnTrackPerformer,
  burnTrackRowId,
  burnTrackTitle,
  CD_SECTORS_PER_SECOND,
  defaultBurnDiscText,
  type BurnGroup,
  type BurnLayoutTrack,
  type BurnRowId,
  type BurnTrack,
} from "@/lib/cd/burnList";
import { isBlankDisc } from "@/lib/cd/cdDiscState";
import { formatTime } from "@/lib/format/format";
import { t } from "@/lib/i18n/i18n";
import {
  HANDLE_POINTER_SENSOR,
  SORT_KEYBOARD_SENSOR,
} from "@/lib/ui/dndSortSensors";
import { useCdBurnListStore } from "@/store/useCdBurnListStore";
import type { CdDisc } from "@/types/cd";
import "./CdBurnList.css";

const SORT_SENSORS = [HANDLE_POINTER_SENSOR, SORT_KEYBOARD_SENSOR];
const SORT_GROUP = "cd-burn-list";

/** The writer lands in a later change; until then Burn stays disabled. */
const WRITER_AVAILABLE = false;

interface CdBurnListProps {
  /** The disc in the drive; burning needs a blank one. */
  disc: CdDisc | null | undefined;
  /** Why this disc can't be burned, when it isn't blank. */
  notice?: string;
}

/** The burn list: what will go on the next CD, editable with or without a disc. */
export function CdBurnList({ disc, notice }: CdBurnListProps) {
  const groups = useCdBurnListStore((s) => s.groups);
  const discTitle = useCdBurnListStore((s) => s.discTitle);
  const discPerformer = useCdBurnListStore((s) => s.discPerformer);
  const moveTrack = useCdBurnListStore((s) => s.moveTrack);
  const setDiscCdText = useCdBurnListStore((s) => s.setDiscCdText);

  const blank = isBlankDisc(disc);
  const freeSectors = blank ? (disc?.freeSectors ?? null) : null;
  const layout = useMemo(() => burnLayout(groups), [groups]);
  const layoutByEntryId = useMemo(
    () => new Map(layout.tracks.map((track) => [track.entryId, track])),
    [layout],
  );
  const rows = useMemo(() => burnRowIds(groups), [groups]);
  const rowIndexById = useMemo(
    () => new Map(rows.map((row, index) => [row, index])),
    [rows],
  );
  const trackCount = burnTrackCount(groups);
  const fits = burnListFits(layout.totalSeconds, freeSectors);
  const freeSeconds =
    freeSectors != null && freeSectors > 0
      ? freeSectors / CD_SECTORS_PER_SECOND
      : null;
  const canBurn = blank && fits && trackCount > 0 && WRITER_AVAILABLE;
  const defaults = defaultBurnDiscText(groups);

  const handleDragEnd = useCallback(
    (event: DragEndEvent) => {
      if (event.canceled) return;
      const sourceId = String(event.operation.source?.id ?? "");
      if (!sourceId.startsWith("track:")) return;
      const next = move(rows, event);
      if (next.every((row, index) => row === rows[index])) return;
      const entryId = sourceId.slice("track:".length);
      const target = burnDropTargetFromRows(groups, next, entryId);
      if (target) moveTrack(entryId, target);
    },
    [groups, moveTrack, rows],
  );

  return (
    <section className="cd-burn-list" aria-label={t("library:cd.burn.title")}>
      <header className="cd-burn-list__header">
        <div className="cd-burn-list__heading">
          <h2 className="cd-burn-list__title">{t("library:cd.burn.title")}</h2>
          <p className="cd-burn-list__summary">
            {t("library:cd.burn.summary", {
              count: trackCount,
              time: formatTime(layout.totalSeconds),
            })}
          </p>
        </div>
        <Button
          variant="primary"
          size="sm"
          disabled={!canBurn}
          className="cd-burn-list__burn"
        >
          <IconDisc2 />
          {t("library:cd.burn.burn")}
        </Button>
      </header>

      {blank ? (
        <CapacityBar
          usedSeconds={layout.totalSeconds}
          freeSeconds={freeSeconds}
          fits={fits}
        />
      ) : null}

      {notice ? <p className="cd-burn-list__notice">{notice}</p> : null}

      {trackCount === 0 ? (
        <p className="cd-burn-list__empty">{t("library:cd.burn.empty")}</p>
      ) : (
        <>
          <div className="cd-burn-list__disc-text">
            <label className="cd-burn-list__field">
              <span>{t("library:cd.burn.discTitle")}</span>
              <TextInput
                value={discTitle ?? defaults.title ?? ""}
                onChange={(event) =>
                  setDiscCdText({ discTitle: event.target.value })
                }
                onBlur={(event) => {
                  if (event.target.value.trim() === "") {
                    setDiscCdText({ discTitle: null });
                  }
                }}
              />
            </label>
            <label className="cd-burn-list__field">
              <span>{t("library:cd.burn.discPerformer")}</span>
              <TextInput
                value={discPerformer ?? defaults.performer ?? ""}
                onChange={(event) =>
                  setDiscCdText({ discPerformer: event.target.value })
                }
                onBlur={(event) => {
                  if (event.target.value.trim() === "") {
                    setDiscCdText({ discPerformer: null });
                  }
                }}
              />
            </label>
            <p className="cd-burn-list__hint">
              {t("library:cd.burn.cdTextHint")}
            </p>
          </div>

          <div className="cd-burn-list__columns" aria-hidden>
            <span />
            <span>{t("library:cd.burn.columns.number")}</span>
            <span>{t("library:cd.burn.columns.title")}</span>
            <span>{t("library:cd.burn.columns.artist")}</span>
            <span className="cd-burn-list__time">
              {t("library:cd.burn.columns.length")}
            </span>
            <span className="cd-burn-list__time">
              {t("library:cd.burn.columns.start")}
            </span>
            <span />
          </div>

          <DragDropProvider sensors={SORT_SENSORS} onDragEnd={handleDragEnd}>
            <ul className="cd-burn-list__rows">
              {groups.map((group) => (
                <BurnGroupRows
                  key={group.id}
                  group={group}
                  layoutByEntryId={layoutByEntryId}
                  rowIndexById={rowIndexById}
                />
              ))}
            </ul>
          </DragDropProvider>
        </>
      )}
    </section>
  );
}

function CapacityBar({
  usedSeconds,
  freeSeconds,
  fits,
}: {
  usedSeconds: number;
  freeSeconds: number | null;
  fits: boolean;
}) {
  const percent =
    freeSeconds != null && freeSeconds > 0
      ? Math.min(100, (usedSeconds / freeSeconds) * 100)
      : 0;
  return (
    <div
      className={[
        "cd-burn-list__capacity",
        !fits && "cd-burn-list__capacity--over",
      ]
        .filter(Boolean)
        .join(" ")}
    >
      <div
        className="cd-burn-list__capacity-track"
        role="meter"
        aria-label={t("library:cd.burn.capacityAria")}
        aria-valuemin={0}
        aria-valuemax={Math.round(freeSeconds ?? 0)}
        aria-valuenow={Math.round(Math.min(usedSeconds, freeSeconds ?? 0))}
      >
        <div
          className="cd-burn-list__capacity-fill"
          style={{ width: `${percent}%` }}
        />
      </div>
      <p className="cd-burn-list__capacity-label">
        {freeSeconds != null
          ? t("library:cd.burn.capacity", {
              used: formatTime(usedSeconds),
              free: formatTime(freeSeconds),
            })
          : t("library:cd.burn.capacityUnknown", {
              used: formatTime(usedSeconds),
            })}
      </p>
      {!fits && freeSeconds != null ? (
        <p className="cd-burn-list__over" role="alert">
          {t("library:cd.burn.overBy", {
            time: formatTime(Math.ceil(usedSeconds - freeSeconds)),
          })}
        </p>
      ) : null}
    </div>
  );
}

function BurnGroupRows({
  group,
  layoutByEntryId,
  rowIndexById,
}: {
  group: BurnGroup;
  layoutByEntryId: Map<string, BurnLayoutTrack>;
  rowIndexById: Map<BurnRowId, number>;
}) {
  return (
    <>
      {burnGroupHasHeader(group) ? (
        <BurnGroupHeader
          group={group}
          index={rowIndexById.get(burnGroupRowId(group.id)) ?? 0}
        />
      ) : null}
      {group.tracks.map((track) => {
        const layout = layoutByEntryId.get(track.entryId);
        if (!layout) return null;
        return (
          <BurnTrackRow
            key={track.entryId}
            track={track}
            layout={layout}
            index={rowIndexById.get(burnTrackRowId(track.entryId)) ?? 0}
            inGroup={burnGroupHasHeader(group)}
          />
        );
      })}
    </>
  );
}

function BurnGroupHeader({
  group,
  index,
}: {
  group: BurnGroup;
  index: number;
}) {
  // A drop target (so a track can land right after it) that never drags.
  const { ref } = useSortable({
    id: burnGroupRowId(group.id),
    index,
    group: SORT_GROUP,
    disabled: { draggable: true },
  });
  const title = [group.title, group.performer].filter(Boolean).join(" — ");
  return (
    <li ref={ref} className="cd-burn-list__group">
      <span className="cd-burn-list__group-title">{title}</span>
      <span className="cd-burn-list__group-meta">
        {t("library:cd.burn.groupGapless", { count: group.tracks.length })}
      </span>
    </li>
  );
}

function BurnTrackRow({
  track,
  layout,
  index,
  inGroup,
}: {
  track: BurnTrack;
  layout: BurnLayoutTrack;
  index: number;
  inGroup: boolean;
}) {
  const removeTrack = useCdBurnListStore((s) => s.removeTrack);
  const setTrackCdText = useCdBurnListStore((s) => s.setTrackCdText);
  const { ref, handleRef, isDragging } = useSortable({
    id: burnTrackRowId(track.entryId),
    index,
    group: SORT_GROUP,
  });

  const remove = useCallback(
    (row: HTMLElement | null) => {
      // Keep keyboard focus on the list: the next row, else the previous.
      const sibling = (row?.nextElementSibling ??
        row?.previousElementSibling) as HTMLElement | null;
      removeTrack(track.entryId);
      if (sibling?.tabIndex === 0) {
        requestAnimationFrame(() => sibling.focus());
      }
    },
    [removeTrack, track.entryId],
  );

  const handleKeyDown = (event: KeyboardEvent<HTMLLIElement>) => {
    if (event.target !== event.currentTarget) return;
    if (event.key === "Delete" || event.key === "Backspace") {
      event.preventDefault();
      remove(event.currentTarget);
    }
  };

  return (
    <li
      ref={ref}
      tabIndex={0}
      className={[
        "cd-burn-list__row",
        inGroup && "cd-burn-list__row--grouped",
        isDragging && "cd-burn-list__row--dragging",
      ]
        .filter(Boolean)
        .join(" ")}
      onKeyDown={handleKeyDown}
    >
      <button
        ref={handleRef}
        type="button"
        className="cd-burn-list__grip"
        aria-label={t("library:cd.burn.dragAria", { number: layout.number })}
      >
        <IconGrip />
      </button>
      <span className="cd-burn-list__number">{layout.number}</span>
      <TextInput
        variant="ghost"
        className="cd-burn-list__cell-input"
        aria-label={t("library:cd.burn.trackTitleAria", {
          number: layout.number,
        })}
        value={burnTrackTitle(track)}
        onChange={(event) => {
          const value = event.target.value;
          setTrackCdText(track.entryId, {
            cdTextTitle: value === track.title ? null : value,
          });
        }}
        onBlur={(event) => {
          if (event.target.value.trim() === "") {
            setTrackCdText(track.entryId, { cdTextTitle: null });
          }
        }}
      />
      <TextInput
        variant="ghost"
        className="cd-burn-list__cell-input"
        aria-label={t("library:cd.burn.trackPerformerAria", {
          number: layout.number,
        })}
        value={burnTrackPerformer(track) ?? ""}
        onChange={(event) => {
          const value = event.target.value;
          setTrackCdText(track.entryId, {
            cdTextPerformer: value === (track.artist ?? "") ? null : value,
          });
        }}
        onBlur={(event) => {
          if (event.target.value.trim() === "") {
            setTrackCdText(track.entryId, { cdTextPerformer: null });
          }
        }}
      />
      <span className="cd-burn-list__time">
        {formatTime(layout.durationSeconds)}
      </span>
      <span className="cd-burn-list__time">
        {formatTime(layout.startSeconds)}
      </span>
      <Button
        variant="ghost"
        size="sm"
        iconOnly
        className="cd-burn-list__remove"
        aria-label={t("library:cd.burn.removeAria", { number: layout.number })}
        onClick={(event) => remove(event.currentTarget.closest("li"))}
      >
        <IconClose />
      </Button>
    </li>
  );
}
