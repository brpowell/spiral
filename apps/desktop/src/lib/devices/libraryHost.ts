import { t } from "@/lib/i18n/i18n";
import { getIntlLocale } from "@/lib/i18n/appLocale";
import type { LibraryHostError } from "@/types/libraryHost";

const HOST_ERROR_KINDS = new Set<LibraryHostError["kind"]>([
  "insecureFolder",
  "devicesInUse",
  "portInUse",
  "libraryMissing",
  "other",
]);

/** Whether a command rejected with a {@link LibraryHostError}. */
export function isLibraryHostError(err: unknown): err is LibraryHostError {
  return (
    typeof err === "object" &&
    err != null &&
    HOST_ERROR_KINDS.has((err as { kind?: unknown }).kind as never)
  );
}

/** Why the host isn't running, in plain words. */
export function describeLibraryHostError(error: LibraryHostError): string {
  switch (error.kind) {
    case "insecureFolder":
      return t("preferences:devices.errors.insecureFolder", {
        reason: error.reason,
      });
    case "devicesInUse":
      return t("preferences:devices.errors.devicesInUse");
    case "portInUse":
      return t("preferences:devices.errors.portInUse", { port: error.port });
    case "libraryMissing":
      return t("preferences:devices.errors.libraryMissing", {
        path: error.path,
      });
    case "other":
      return t("preferences:devices.errors.other", { message: error.message });
  }
}

/** A failed devices command, in plain words. */
export function describeDevicesCommandError(err: unknown): string {
  if (isLibraryHostError(err)) return describeLibraryHostError(err);
  if (err instanceof Error) return err.message;
  return String(err);
}

/** When a device paired or was last seen, such as "Mar 3, 2026, 9:41 PM". */
export function formatDeviceTime(
  ms: number,
  locale: string = getIntlLocale(),
): string {
  const date = new Date(ms);
  if (Number.isNaN(date.getTime())) return "—";
  return date.toLocaleString(locale, {
    dateStyle: "medium",
    timeStyle: "short",
  });
}
