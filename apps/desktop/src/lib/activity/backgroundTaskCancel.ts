import { t } from "@/lib/i18n/i18n";

export class BackgroundTaskCancelledError extends Error {
  readonly toastLabel: string;
  readonly toastDetail?: string;
  /**
   * Auto-dismiss delay for the cancelled toast. `null` keeps it until dismissed.
   * When omitted, the store uses its default cancelled dismiss delay.
   */
  readonly dismissMs?: number | null;

  constructor(
    toastLabel = t("toasts:cancelled"),
    options?: { detail?: string; dismissMs?: number | null },
  ) {
    super("cancelled");
    this.name = "BackgroundTaskCancelledError";
    this.toastLabel = toastLabel;
    this.toastDetail = options?.detail;
    this.dismissMs = options?.dismissMs;
  }
}

export function isBackgroundTaskCancelledError(
  err: unknown,
): err is BackgroundTaskCancelledError {
  return err instanceof BackgroundTaskCancelledError;
}
