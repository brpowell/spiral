import { ejectCdDisc } from "@/lib/tauri";
import { t, type TranslationKey } from "@/lib/i18n/i18n";
import { isMissingFileErrorDetail } from "@/lib/tracks/missingFileTrack";
import { lyricsAmbiguousSettleOptions } from "@/lib/lyrics/lyricsFetchToastSettle";
import { describeSourceError } from "@/lib/files/sourceAccess";
import { describeLibraryHostError } from "@/lib/devices/libraryHost";
import { formatPeerOutcomeTitle } from "./toastPeerOutcomes";
import { burnErrorText, burnAttentionText } from "@/lib/cd/cdBurnText";
import type { CdBurnError, CdBurnErrorCode, CdBurnState } from "@/types/cdBurn";
import type { ReconcileSummary } from "@/types/source";
import type {
  BackgroundTaskAction,
  BackgroundTaskSettleAsOptions,
  ShowToastOptions,
} from "@/store/useBackgroundTasksStore";
import type { LibraryHostError } from "@/types/libraryHost";
import type { TrackId } from "@/types/track";

/** Shared toast option shape for production helpers and Toast Lab presets. */
export type ToastPayload = ShowToastOptions;

function withOptionalDismiss(
  payload: ToastPayload,
  dismissMs?: number | null,
): ToastPayload {
  if (dismissMs === undefined) return payload;
  return { ...payload, dismissMs };
}

function labelFromError(err: unknown, fallbackKey: TranslationKey): string {
  if (typeof err === "string" && err.trim()) return err;
  if (err instanceof Error && err.message.trim()) return err.message;
  return t(fallbackKey);
}

// —— Queue ——

export function queueAddedPayload(
  tracks: Array<{ title: string }>,
  options?: { dismissMs?: number | null },
): ToastPayload | null {
  if (tracks.length === 0) return null;
  const count = tracks.length;
  return withOptionalDismiss(
    {
      key: "queue-added",
      label: t("toasts:queue.added", { count }),
      ...(count === 1 ? { detail: tracks[0].title } : {}),
    },
    options?.dismissMs,
  );
}

// —— Playlist ——

export function playlistAddedPayload(
  tracks: Array<{ title: string }>,
  playlistTitle: string,
  options?: { dismissMs?: number | null },
): ToastPayload | null {
  if (tracks.length === 0) return null;
  const count = tracks.length;
  return withOptionalDismiss(
    {
      key: "playlist-added",
      label: t("toasts:playlist.added", {
        count,
        playlist: playlistTitle,
      }),
      ...(count === 1 ? { detail: tracks[0].title } : {}),
    },
    options?.dismissMs,
  );
}

// —— Burn list ——

export function cdAddedPayload(
  tracks: Array<{ title: string }>,
  options?: { dismissMs?: number | null },
): ToastPayload | null {
  if (tracks.length === 0) return null;
  const count = tracks.length;
  return withOptionalDismiss(
    {
      key: "cd-added",
      label: t("toasts:cd.added"),
      detail:
        count === 1 ? tracks[0].title : t("toasts:cd.addedDetail", { count }),
    },
    options?.dismissMs,
  );
}

// —— Library ——

/**
 * Removed tracks whose files couldn't be trashed because their music folder
 * didn't answer. They stay out of the library; the files are untouched.
 */
export function removedFilesUnreachablePayload(
  count: number,
  options?: { dismissMs?: number | null },
): ToastPayload | null {
  if (count <= 0) return null;
  return withOptionalDismiss(
    {
      key: "remove-files-unreachable",
      status: "warning",
      label: t("toasts:library.trashUnreachable", { count }),
      detail: t("toasts:library.trashUnreachableDetail", { count }),
    },
    options?.dismissMs,
  );
}

// —— Playback ——

/** A track's file wasn't found, or its music folder is offline (`sourceOffline`). */
export function playbackFileMissingPayload(
  track: { title: string; sourceOffline?: boolean },
  options?: { dismissMs?: number | null },
): ToastPayload {
  return withOptionalDismiss(
    {
      key: "playback-file-missing",
      label: track.sourceOffline
        ? t("toasts:playback.sourceOffline")
        : t("toasts:playback.fileMissing"),
      detail: track.title,
    },
    options?.dismissMs,
  );
}

/** Several tracks skipped in a row; shares the single track's toast slot. */
export function playbackFilesMissingPayload(
  count: number,
  options?: { dismissMs?: number | null; allSourceOffline?: boolean },
): ToastPayload {
  return withOptionalDismiss(
    {
      key: "playback-file-missing",
      label: t("toasts:playback.filesMissing", { count }),
      detail: options?.allSourceOffline
        ? t("toasts:playback.filesMissingOfflineDetail")
        : t("toasts:playback.filesMissingDetail"),
    },
    options?.dismissMs,
  );
}

// —— Organize ——

export function organizeRunningLabel(name: string): string {
  return t("toasts:organize.running", { name });
}

/** A folder's files couldn't be worked out, so nothing moved. */
export function organizeFailedPayload(
  name: string,
  err: unknown,
  options?: { dismissMs?: number | null },
): ToastPayload {
  return withOptionalDismiss(
    {
      label: t("toasts:organize.failedFallback", { name }),
      detail: describeSourceError(err),
    },
    options?.dismissMs,
  );
}

// —— Music folders ——

/** A scan's result as the settled state of its running background task. */
export function sourceScanSettleOptions(
  name: string,
  summary: Parameters<typeof sourceScanPayload>[1],
  options?: { dismissMs?: number | null },
): BackgroundTaskSettleAsOptions {
  const { label, detail, status } = sourceScanPayload(name, summary, options);
  return {
    label,
    detail,
    status: status === "warning" ? "warning" : "success",
    ...(options?.dismissMs !== undefined
      ? { dismissMs: options.dismissMs }
      : {}),
  };
}

/** What a rescan found, listing only what changed. */
export function sourceScanPayload(
  name: string,
  summary: Pick<
    ReconcileSummary,
    "added" | "updated" | "moved" | "missing" | "restored" | "failed"
  >,
  options?: { dismissMs?: number | null },
): ToastPayload {
  const { added, updated, moved, missing, restored, failed } = summary;
  const changes = [
    added > 0 && t("toasts:sourceScan.added", { count: added }),
    updated > 0 && t("toasts:sourceScan.updated", { count: updated }),
    moved > 0 && t("toasts:sourceScan.moved", { count: moved }),
    missing > 0 && t("toasts:sourceScan.missing", { count: missing }),
    restored > 0 && t("toasts:sourceScan.restored", { count: restored }),
    failed > 0 && t("toasts:sourceScan.failed", { count: failed }),
  ].filter(Boolean);
  return withOptionalDismiss(
    {
      label: name
        ? t("toasts:sourceScan.done", { name })
        : t("toasts:sourceScan.doneUnnamed"),
      detail:
        changes.length > 0
          ? changes.join(", ")
          : t("toasts:sourceScan.noChanges"),
      status: failed > 0 ? "warning" : "success",
    },
    options?.dismissMs,
  );
}

/** Library playback unexpected failure (§6 + §4.3 generic). */
export function libraryPlaybackFailedPayload(options?: {
  dismissMs?: number | null;
  logLink?: boolean;
}): ToastPayload {
  return withOptionalDismiss(
    {
      key: "library-playback-error",
      label: t("toasts:playback.failed"),
      detail: t("toasts:playback.failedDetail"),
      ...(options?.logLink ? { logLink: options.logLink } : {}),
    },
    options?.dismissMs,
  );
}

/** Library load unexpected failure (§6 + §4.3 generic). */
export function libraryLoadFailedPayload(options?: {
  dismissMs?: number | null;
  logLink?: boolean;
}): ToastPayload {
  return withOptionalDismiss(
    {
      key: "library-load-error",
      label: t("toasts:library.loadFailed"),
      detail: t("toasts:library.loadFailedDetail"),
      ...(options?.logLink ? { logLink: options.logLink } : {}),
    },
    options?.dismissMs,
  );
}

/** File-picker / pre-import unexpected failure (§6 + §4.3 generic). */
export function importPickerFailedPayload(options?: {
  dismissMs?: number | null;
  logLink?: boolean;
}): ToastPayload {
  return withOptionalDismiss(
    {
      key: "import-picker-error",
      label: t("toasts:import.pickerFailed"),
      detail: t("toasts:import.pickerFailedDetail"),
      ...(options?.logLink ? { logLink: options.logLink } : {}),
    },
    options?.dismissMs,
  );
}

export function cdPlaybackFailurePayload(
  kind: "disconnected" | "no_disc" | "unreadable" | "generic",
  message: string,
  options?: {
    dismissMs?: number | null;
    /** Only for generic/unhandled failures — known kinds stay toast-only. */
    logLink?: boolean;
  },
): ToastPayload {
  const label =
    kind === "disconnected" || kind === "unreadable"
      ? t("playback:cd.disconnected.label")
      : t("playback:cd.playbackFailed.label");
  const detail =
    kind === "disconnected"
      ? t("playback:cd.disconnected.detail")
      : kind === "no_disc"
        ? t("playback:cd.noDisc.detail")
        : kind === "unreadable"
          ? t("playback:cd.unreadable.detail")
          : message;

  return withOptionalDismiss(
    {
      key: "cd-playback-error",
      label,
      detail,
      ...(kind === "generic" && options?.logLink
        ? { logLink: options.logLink }
        : {}),
    },
    options?.dismissMs,
  );
}

/** Playback hit unreadable disc sectors and is playing silence over them. */
export function cdPlaybackDamagedPayload(
  trackNumber: number,
  options?: { dismissMs?: number | null },
): ToastPayload {
  return withOptionalDismiss(
    {
      key: "cd-playback-damaged",
      label: t("playback:cd.damaged.label"),
      detail: t("playback:cd.damaged.detail", { track: trackNumber }),
      status: "warning",
      logLink: true,
    },
    options?.dismissMs,
  );
}

// —— Track metadata ——

/** Confirms a multi-file tag write so the effect is visible after the fact. */
export function tagWriteSavedPayload(
  count: number,
  options?: { dismissMs?: number | null },
): ToastPayload | null {
  if (count < 2) return null;
  return withOptionalDismiss(
    {
      key: "tag-write-saved",
      label: t("toasts:trackMetadata.saved", { count }),
      status: "success",
    },
    options?.dismissMs,
  );
}

/**
 * Bulk metadata-save toast (toast-conventions peer counters).
 * `missing` counts as unresolved with `failed` — the update was requested
 * and could not complete. 1 unresolved → inline detail; 2+ → View logs.
 */
export function bulkTrackMetadataSavePayload(options: {
  updated: number;
  errors: string[];
  dismissMs?: number | null;
}): ToastPayload | null {
  const { updated, errors, dismissMs } = options;
  if (errors.length === 0) return null;

  const missingErrors = errors.filter(isMissingFileErrorDetail);
  const failedErrors = errors.filter((line) => !isMissingFileErrorDetail(line));
  const missing = missingErrors.length;
  const failed = failedErrors.length;
  const unresolved = missing + failed;

  const label = formatPeerOutcomeTitle(
    [
      ...(updated > 0
        ? [
            {
              text: t("toasts:trackMetadata.updated", { count: updated }),
              anchored: true,
            },
          ]
        : []),
      ...(missing > 0
        ? [
            {
              text: t("toasts:trackMetadata.missing", { count: missing }),
            },
          ]
        : []),
      ...(failed > 0
        ? [
            {
              text: t("toasts:trackMetadata.failed", { count: failed }),
            },
          ]
        : []),
    ],
    {
      operation: t("toasts:trackMetadata.operation"),
      fallback: t("toasts:trackMetadata.saveFailed"),
    },
  );

  const status = updated > 0 ? "warning" : "error";

  if (unresolved === 1) {
    return withOptionalDismiss(
      {
        key: "track-metadata-save",
        label,
        status,
        detail:
          missingErrors[0] ??
          failedErrors[0] ??
          t("toasts:trackMetadata.saveFailed"),
      },
      dismissMs,
    );
  }

  return withOptionalDismiss(
    {
      key: "track-metadata-save",
      label,
      status,
      logLink: true,
    },
    dismissMs,
  );
}

// —— Activity / diagnostics ——

export function activityLogCopiedPayload(
  count: number,
  options?: { dismissMs?: number | null },
): ToastPayload | null {
  if (count <= 0) return null;
  return withOptionalDismiss(
    {
      key: "activity-log-copied",
      label: t("toasts:activityLog.copied", { count }),
    },
    options?.dismissMs,
  );
}

export function diagnosticsCopiedPayload(options?: {
  dismissMs?: number | null;
}): ToastPayload {
  return withOptionalDismiss(
    {
      key: "diagnostics-export-copied",
      label: t("toasts:diagnostics.copied"),
    },
    options?.dismissMs,
  );
}

export function diagnosticsSavedPayload(
  fileName: string,
  options?: { dismissMs?: number | null },
): ToastPayload {
  return withOptionalDismiss(
    {
      key: "diagnostics-export-saved",
      label: t("toasts:diagnostics.exported", { fileName }),
    },
    options?.dismissMs,
  );
}

// —— Packs ——

/**
 * Registry download/install failure (§6 single-subject + §4.3 generic).
 * Friendly copy in the toast; technical detail lives in the linked activity log.
 */
export function packDownloadFailedPayload(
  name: string,
  options?: {
    dismissMs?: number | null;
    logLink?: boolean;
  },
): ToastPayload {
  return withOptionalDismiss(
    {
      key: "pack-registry-download",
      label: t("toasts:packs.downloadFailed", { name }),
      detail: t("toasts:packs.downloadFailedDetail"),
      ...(options?.logLink ? { logLink: options.logLink } : {}),
    },
    options?.dismissMs,
  );
}

/**
 * Bulk pack update toast rules (peer counters — see toast-conventions.mdc §1–4).
 * - Title: number-first peer clauses, middot-joined, zero-suppressed.
 * - Prefix `Update:` when every surviving clause is generic (all-fail).
 * - Color from success/fail: all ok → success; mixed → warning; zero success → error.
 * - Exactly 1 failure → inline detail; 2+ → View logs.
 */
export function packUpdatesSettleOptions(options: {
  updated: number;
  failed: number;
  /** Per-item error strings (activity log); not shown inline for 2+ failures. */
  errors: string[];
}): BackgroundTaskSettleAsOptions & { label: string } {
  const { updated, failed } = options;

  const label = formatPeerOutcomeTitle(
    [
      ...(updated > 0
        ? [
            {
              text: t("toasts:packs.updatedCount", { count: updated }),
              anchored: true,
            },
          ]
        : []),
      ...(failed > 0
        ? [{ text: t("toasts:packs.updateFailedCount", { count: failed }) }]
        : []),
    ],
    {
      operation: t("toasts:packs.updateOperation"),
      fallback: t("toasts:packs.updateFailedFallback"),
    },
  );

  if (failed === 0) {
    return { status: "success", label };
  }

  const status = updated > 0 ? "warning" : "error";

  if (failed === 1) {
    return {
      status,
      label,
      detail: t("toasts:packs.downloadFailedDetail"),
      logLink: true,
    };
  }

  return {
    status,
    label,
    logLink: true,
  };
}

// —— Themes ——

export function themeSaveFailedPayload(
  err?: unknown,
  options?: { dismissMs?: number | null },
): ToastPayload {
  return withOptionalDismiss(
    {
      key: "theme-editor-save",
      label: labelFromError(err, "toasts:themes.saveFailed"),
    },
    options?.dismissMs,
  );
}

export function themeActivateFailedPayload(
  err?: unknown,
  options?: { dismissMs?: number | null },
): ToastPayload {
  return withOptionalDismiss(
    {
      key: "theme-editor-activate",
      label: labelFromError(err, "toasts:themes.activateFailed"),
    },
    options?.dismissMs,
  );
}

export function themeCreateFailedPayload(
  err?: unknown,
  options?: { dismissMs?: number | null },
): ToastPayload {
  return withOptionalDismiss(
    {
      key: "theme-create",
      label: labelFromError(err, "toasts:themes.createFailed"),
    },
    options?.dismissMs,
  );
}

export function themeApplyFailedPayload(
  err?: unknown,
  options?: { dismissMs?: number | null },
): ToastPayload {
  return withOptionalDismiss(
    {
      key: "theme-apply",
      label: labelFromError(err, "toasts:themes.applyFailed"),
    },
    options?.dismissMs,
  );
}

// —— Lyrics (instant) ——

export function lyricsNoneMissingPayload(options?: {
  dismissMs?: number | null;
}): ToastPayload {
  return withOptionalDismiss(
    {
      label: t("toasts:lyricsMissing.noneMissing"),
    },
    options?.dismissMs,
  );
}

export function lyricsAmbiguousPayload(
  title: string,
  options?: { dismissMs?: number | null; trackId?: TrackId },
): ToastPayload {
  const settle = lyricsAmbiguousSettleOptions(title, options?.trackId ?? "");
  return withOptionalDismiss(
    {
      key: "lyrics-fetch-bulk",
      label: settle.label,
      status: settle.status,
      actions: settle.actions,
    },
    options?.dismissMs,
  );
}

// —— CD metadata ——

export function cdMetadataFoundSettleOptions(options?: {
  album?: string | null;
}): BackgroundTaskSettleAsOptions {
  const album = options?.album?.trim();
  return {
    status: "success",
    label: t("toasts:cdMetadata.found"),
    ...(album ? { detail: album } : {}),
  };
}

export function cdHeroArtFetchedSettleOptions(options?: {
  album?: string | null;
}): BackgroundTaskSettleAsOptions {
  const album = options?.album?.trim();
  return {
    status: "success",
    label: t("toasts:cdMetadata.fetchedArt"),
    ...(album ? { detail: album } : {}),
  };
}

export function cdMetadataNotFoundSettleOptions(): BackgroundTaskSettleAsOptions {
  return {
    status: "warning",
    label: t("toasts:cdMetadata.notFound"),
  };
}

/** Lookup transport / HTTP failure (§6 + §4.3 generic). Rust already logged the error. */
export function cdMetadataFailedSettleOptions(options: {
  logLink: boolean;
}): BackgroundTaskSettleAsOptions {
  return {
    status: "error",
    label: t("toasts:cdMetadata.failed"),
    detail: t("toasts:cdMetadata.failedDetail"),
    logLink: options.logLink,
  };
}

/** Unexpected CD import abort (§6 + §4.3 generic). Raw errors stay in the activity log. */
export function cdImportFailedSettleOptions(options: {
  logLink: boolean;
}): BackgroundTaskSettleAsOptions {
  return {
    status: "error",
    label: t("toasts:import.cdFailed"),
    detail: t("toasts:import.cdFailedDetail"),
    logLink: options.logLink,
  };
}

/** Opens the page of the CD being burned, or just burned. */
export function cdBurnShowAction(): BackgroundTaskAction {
  return {
    id: "show-burn",
    label: t("toasts:burn.show"),
    variant: "secondary",
    dismissOnClick: false,
    // Not imported up front: the burn store makes these toasts.
    onClick: () =>
      void import("@/store/useCdBurnStore").then(({ useCdBurnStore }) =>
        useCdBurnStore.getState().show(),
      ),
  };
}

/** Pushes out a disc that can't be burned, so another can go in. */
export function cdBurnEjectAction(driveId: string): BackgroundTaskAction {
  return {
    id: "eject-burn",
    label: t("toasts:burn.eject"),
    variant: "secondary",
    dismissOnClick: false,
    // Not through the CD store, which would close the page of the burn. If it
    // fails, the toast keeps asking.
    onClick: () =>
      void ejectCdDisc(driveId).catch((error: unknown) =>
        console.error("Couldn't eject the disc:", error),
      ),
  };
}

/** Longer than a brief toast: a burn takes minutes, so nobody is watching for it. */
const CD_BURNED_DISMISS_MS = 5000;

export function cdBurnFinishedSettleOptions(
  burn: CdBurnState,
): BackgroundTaskSettleAsOptions {
  const problem = burnAttentionText(burn);
  if (problem != null) {
    return {
      status: "warning",
      label: t("toasts:burn.finishedUnsure"),
      detail: problem,
      actions: [{ ...cdBurnShowAction(), dismissOnClick: true }],
    };
  }
  return {
    status: "success",
    label: t("toasts:burn.finished"),
    detail: burn.discTitle || undefined,
    dismissMs: CD_BURNED_DISMISS_MS,
  };
}

/** Failures whose text can't say much; the log has what the drive answered. */
const CD_BURN_LOGGED_CODES: ReadonlySet<CdBurnErrorCode> = new Set([
  "invalidPlan",
  "source",
  "cueSheetRejected",
  "commandRejected",
  "driveFault",
  "unknown",
]);

/** A burn that couldn't start (nothing to show yet) or stopped on an error. */
export function cdBurnFailedPayload(
  error: CdBurnError | null,
  options: { actions?: BackgroundTaskAction[]; dismissMs?: number | null },
): ToastPayload & { status: "error" } {
  return {
    key: "cd-burn",
    status: "error",
    label: error?.discSpoiled
      ? t("toasts:burn.failedSpoiled")
      : t("toasts:burn.failed"),
    detail: error ? burnErrorText(error) : t("library:cd.burn.errors.unknown"),
    actions: options.actions?.map((action) => ({
      ...action,
      dismissOnClick: true,
    })),
    logLink: error == null || CD_BURN_LOGGED_CODES.has(error.code),
    ...(options.dismissMs === undefined
      ? {}
      : { dismissMs: options.dismissMs }),
  };
}

/** An update restarts Spiral, which would end the burn. */
export function updateBlockedByBurnPayload(): ToastPayload {
  return {
    key: "update-blocked-by-burn",
    status: "warning",
    label: t("toasts:burn.updateBlocked"),
    detail: t("toasts:burn.updateBlockedDetail"),
  };
}

/** The update is in, but Spiral couldn't restart into it because of a burn. */
export function updateNeedsRestartPayload() {
  return {
    status: "info",
    label: t("common:updates.needsRestart.label"),
    detail: t("common:updates.needsRestart.detail"),
  } as const;
}

// —— Devices ——

/**
 * Settings › Devices › Connect a device: a device was approved and stored. The
 * name comes from the device, so it is the plain-text detail.
 */
export function devicePairedPayload(
  name: string | null,
  options?: { dismissMs?: number | null },
): ToastPayload {
  return withOptionalDismiss(
    {
      key: "device-paired",
      label: t("toasts:devices.paired"),
      ...(name ? { detail: name } : {}),
    },
    options?.dismissMs,
  );
}

/**
 * Settings › Devices › Connect a device: a device that was already paired
 * scanned the code and reached this computer again. Plain-text name detail.
 */
export function deviceReconnectedPayload(
  name: string | null,
  options?: { dismissMs?: number | null },
): ToastPayload {
  return withOptionalDismiss(
    {
      key: "device-reconnected",
      label: t("toasts:devices.reconnected"),
      ...(name ? { detail: name } : {}),
    },
    options?.dismissMs,
  );
}

/**
 * Settings › Devices: the host is switched on but couldn't start. Each known
 * cause has its own plain-words fix; an unexpected one gets generic advice so
 * no raw error reaches the toast (§4a).
 */
export function deviceHostFailedPayload(
  error: LibraryHostError,
  options?: { dismissMs?: number | null },
): ToastPayload {
  return withOptionalDismiss(
    {
      key: "device-host-error",
      label: t("toasts:devices.hostFailed"),
      detail:
        error.kind === "other"
          ? t("toasts:devices.hostFailedDetail")
          : describeLibraryHostError(error),
    },
    options?.dismissMs,
  );
}

// —— Updates ——

export function availableUpdatePayload(
  version: string,
  actions: BackgroundTaskAction[],
  options?: { dismissMs?: number | null; simulated?: boolean },
): ToastPayload {
  return withOptionalDismiss(
    {
      key: "updater",
      status: "info",
      label: t("common:updates.available.label"),
      detail: options?.simulated
        ? `Version ${version} is ready to install. (simulated)`
        : t("common:updates.available.detail", { version }),
      actions,
    },
    options?.dismissMs,
  );
}

export function availableUpdateActions(handlers: {
  onUpdate: () => void;
  onWhatsNew: () => void;
}): BackgroundTaskAction[] {
  return [
    {
      id: "update",
      label: t("common:updates.available.update"),
      variant: "primary",
      onClick: handlers.onUpdate,
    },
    {
      id: "whats-new",
      label: t("common:updates.available.whatsNew"),
      variant: "secondary",
      onClick: handlers.onWhatsNew,
    },
  ];
}

export function updaterCheckErrorPayload(
  detail: string,
  options?: { dismissMs?: number | null },
): ToastPayload {
  return withOptionalDismiss(
    {
      key: "updater",
      label: t("common:updates.error.check"),
      detail,
    },
    options?.dismissMs,
  );
}
