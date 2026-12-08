/** Why the library host isn't running though it is switched on. */
export type LibraryHostError =
  | { kind: "insecureFolder"; path: string; reason: string }
  | { kind: "devicesInUse"; path: string }
  | { kind: "portInUse"; port: number }
  | { kind: "libraryMissing"; path: string }
  | { kind: "notRunning" }
  | { kind: "noAddresses" }
  | { kind: "disabled" }
  | { kind: "other"; message: string };

/** Settings › Devices: the host's switch and where it stands. */
export interface LibraryHostStatus {
  enabled: boolean;
  running: boolean;
  /** The port it listens on, or the saved one while it doesn't. */
  port: number | null;
  /** This machine's LAN addresses while it runs. */
  addresses: string[];
  error: LibraryHostError | null;
}

/** A device paired with this library. */
export interface PairedDevice {
  id: string;
  /** Chosen on the device: always render as plain text. */
  name: string;
  /** Unix milliseconds. */
  pairedAtMs: number;
  /**
   * Unix milliseconds, to within a minute. Starts at the pairing time; null
   * only for a device paired by an older build that never connected after.
   */
  lastSeenAtMs: number | null;
  /**
   * Unix milliseconds, to within a minute: when it last said it holds the
   * library up to `lastSyncedRev` (it stored what it fetched, or found
   * nothing new). Null until it syncs after pairing.
   */
  lastSyncedAtMs: number | null;
  /** The library rev it holds, as of `lastSyncedAtMs`. */
  lastSyncedRev: number | null;
}

/**
 * The paired devices connected right now: those with a request in flight or
 * one within the host's idle window (90 s). Empty while the host is stopped.
 */
export interface ConnectedDevices {
  /** Device ids, sorted. */
  connected: string[];
}

/**
 * What Connect a device gets when it opens the pairing window. Holds the one-time
 * secret: keep it in the dialog's state only, never log or store it.
 */
export interface PairingInvite {
  /** Matches {@link PairingWindowEvent.generation} for this opening. */
  generation: number;
  /** The QR code's text, `spiral://pair?...`. */
  uri: string;
  qr: QrMatrix;
  /** From when the window opened until it closes unused. */
  expiresInMs: number;
}

/** A QR code's modules, row by row, true for dark. No quiet zone. */
export interface QrMatrix {
  size: number;
  modules: boolean[];
  /** The square in the middle left clear for the brandmark, in modules. */
  logo: QrRegion;
}

/** A square of modules: its top-left corner and side. */
export interface QrRegion {
  x: number;
  y: number;
  size: number;
}

/** Why the pairing window closed. */
export type PairingCloseReason =
  | "expired"
  | "paired"
  | "declined"
  | "notConfirmed"
  | "deviceLeft"
  /** A second device used the code while one was confirming: neither pairs. */
  | "contested"
  /** A device already paired scanned it to find this computer again. */
  | "reconnected"
  | "failed"
  /** The host closed it: the dialog closed, or the host stopped. */
  | "closed";

/** The pairing window changed. Never carries the secret. */
export interface PairingWindowEvent {
  generation: number;
  state: "open" | "confirming" | "closed";
  reason: PairingCloseReason | null;
  /** The device that scanned the code, for `reconnected`. */
  deviceId: string | null;
}

/** A device asks to pair, or the question went away unanswered. */
export type PairingRequestEvent =
  /** Chosen on the device: always render `name` as plain text. */
  | {
      kind: "ask";
      id: number;
      name: string;
      /** 4 digits the device shows too: they match if it's the user's device. */
      code: string;
      /** How long the host waits for the answer before it gives up. */
      expiresInMs: number;
    }
  | { kind: "dismiss"; id: number };
