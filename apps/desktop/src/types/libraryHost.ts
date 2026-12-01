/** Why the library host isn't running though it is switched on. */
export type LibraryHostError =
  | { kind: "insecureFolder"; path: string; reason: string }
  | { kind: "devicesInUse"; path: string }
  | { kind: "portInUse"; port: number }
  | { kind: "libraryMissing"; path: string }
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
