import { t } from "@/lib/i18n/i18n";
import { getIntlLocale } from "@/lib/i18n/appLocale";
import type {
  LibraryHostError,
  PairedDevice,
  PairingCloseReason,
} from "@/types/libraryHost";

const HOST_ERROR_KINDS = new Set<LibraryHostError["kind"]>([
  "insecureFolder",
  "devicesInUse",
  "portInUse",
  "libraryMissing",
  "notRunning",
  "noAddresses",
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
    case "notRunning":
      return t("preferences:devices.errors.notRunning");
    case "noAddresses":
      return t("preferences:devices.errors.noAddresses");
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

/**
 * Why the pairing window closed, in plain words. `closed` means the host
 * closed it while the dialog was still open: the host stopped.
 */
export function describePairingCloseReason(
  reason: Exclude<PairingCloseReason, "paired">,
): string {
  switch (reason) {
    case "expired":
      return t("preferences:devices.connect.closed.expired");
    case "tooManyWrongCodes":
      return t("preferences:devices.connect.closed.tooManyWrongCodes");
    case "declined":
      return t("preferences:devices.connect.closed.declined");
    case "notConfirmed":
      return t("preferences:devices.connect.closed.notConfirmed");
    case "deviceLeft":
      return t("preferences:devices.connect.closed.deviceLeft");
    case "failed":
      return t("preferences:devices.connect.closed.failed");
    case "closed":
      return t("preferences:devices.connect.closed.hostStopped");
  }
}

/** How a closed pairing window should look: its tone. */
export type PairingCloseTone = "neutral" | "warning" | "error";

/**
 * The tone for a window that closed without pairing: your own decline is
 * neutral, running out of time is a warning, and anything that broke is an
 * error.
 */
export function pairingCloseTone(
  reason: Exclude<PairingCloseReason, "paired">,
): PairingCloseTone {
  switch (reason) {
    case "declined":
      return "neutral";
    case "expired":
    case "notConfirmed":
    case "deviceLeft":
      return "warning";
    case "tooManyWrongCodes":
    case "failed":
    case "closed":
      return "error";
  }
}

/**
 * Whether two device names would look the same in the list: equal after
 * Unicode compatibility folding, ignoring case and surrounding space.
 */
export function sameDeviceName(a: string, b: string): boolean {
  const fold = (name: string) => name.normalize("NFKC").trim().toLowerCase();
  return fold(a) === fold(b);
}

/**
 * Paired devices in list order: by name, and within a name the host numbered
 * ("iPhone", "iPhone (2)", "iPhone (3)") the highest number first, since the
 * latest is likely the one in use.
 */
export function sortDevices(devices: readonly PairedDevice[]): PairedDevice[] {
  const collator = new Intl.Collator(getIntlLocale(), {
    sensitivity: "base",
    numeric: true,
  });
  const parts = (name: string) => {
    const numbered = /^(.*) \((\d+)\)$/.exec(name);
    return numbered
      ? { base: numbered[1], n: Number(numbered[2]) }
      : { base: name, n: 1 };
  };
  return [...devices].sort((a, b) => {
    const pa = parts(a.name);
    const pb = parts(b.name);
    return (
      collator.compare(pa.base.normalize("NFKC"), pb.base.normalize("NFKC")) ||
      pb.n - pa.n ||
      b.pairedAtMs - a.pairedAtMs
    );
  });
}

/** Time left as m:ss, never below 0:00. */
export function formatCountdown(ms: number): string {
  const total = Math.max(0, Math.ceil(ms / 1000));
  const minutes = Math.floor(total / 60);
  const seconds = total % 60;
  return `${minutes}:${String(seconds).padStart(2, "0")}`;
}
