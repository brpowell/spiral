/** Why the library host isn't running though it is switched on. */
export type LibraryHostError =
  | { kind: "insecureFolder"; path: string; reason: string }
  | { kind: "devicesInUse"; path: string }
  | { kind: "portInUse"; port: number }
  | { kind: "libraryMissing"; path: string }
  | { kind: "notRunning" }
  | { kind: "noAddresses" }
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
  /** Unix milliseconds; null if it never connected after pairing. */
  lastSeenAtMs: number | null;
}

/**
 * What Add device gets when it opens the pairing window. Holds the one-time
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

/**
 * What Reconnect a device shows: the running host's addresses and key pin.
 * No secret, so it grants nothing.
 */
export interface ReconnectCode {
  /** The QR code's text, `spiral://reconnect?...`. */
  uri: string;
  qr: QrMatrix;
}

/** A QR code's modules, row by row, true for dark. No quiet zone. */
export interface QrMatrix {
  size: number;
  modules: boolean[];
}

/** Why the pairing window closed. */
export type PairingCloseReason =
  | "expired"
  | "tooManyWrongCodes"
  | "paired"
  | "declined"
  | "notConfirmed"
  | "deviceLeft"
  | "failed"
  /** The host closed it: the dialog closed, or the host stopped. */
  | "closed";

/** The pairing window changed. Never carries the secret. */
export interface PairingWindowEvent {
  generation: number;
  state: "open" | "confirming" | "closed";
  reason: PairingCloseReason | null;
}

/** A device asks to pair, or the question went away unanswered. */
export type PairingRequestEvent =
  /** Chosen on the device: always render `name` as plain text. */
  { kind: "ask"; id: number; name: string } | { kind: "dismiss"; id: number };
