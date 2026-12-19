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
   * Unix milliseconds, to within a minute: when it last caught up: said it
   * holds the library up to `lastSyncedRev`, or reported the downloads it
   * holds. Null until it syncs after pairing.
   */
  lastSyncedAtMs: number | null;
  /** The library rev it holds, as of `lastSyncedAtMs`. */
  lastSyncedRev: number | null;
  /** It can store tracks for offline playback, as its last hello said. */
  supportsDownloads: boolean;
  /** Free space for downloads in bytes, as its last hello said. */
  freeBytes: number | null;
  /** The size of its storage in bytes, as its last hello said. */
  totalBytes: number | null;
  /** What it looks like, as its last hello said. */
  shape: DeviceShape | null;
}

/** Roughly what a device looks like. It never names the model. */
export interface DeviceShape {
  kind: "phone" | "tablet";
  /** Width and height in pixels, held upright. From the device: any size. */
  screen: [number, number];
  /** What interrupts the screen: `pill` is a notch or an island. */
  front: "pill" | "punch" | "home_button" | "plain";
}

/**
 * The paired devices connected right now: those with a request in flight or
 * one within the host's idle window (90 s). Empty while the host is stopped.
 */
export interface ConnectedDevices {
  /** Device ids, sorted. */
  connected: string[];
  /** Those syncing, by id: how far along, 0 to 100. */
  syncing: Record<string, number>;
  /** The ids of the tracks being sent to each, by device id. */
  downloading: Record<string, string[]>;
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

/**
 * Where a track stands on a device. Downloaded only once the device has
 * confirmed it holds the current audio; an edit made while the device is
 * away shows as queued or removing until it syncs.
 */
export type TrackDownloadStatus =
  "downloaded" | "queued" | "removing" | "outOfDate" | "notDownloaded";

/** One row of a device's page. */
export interface DownloadTrack {
  id: string;
  /** Null for a track deleted from the library that the device still holds. */
  title: string | null;
  artist: string | null;
  album: string | null;
  fileSize: number | null;
  status: TrackDownloadStatus;
}

/** How many tracks have each status. */
export type DownloadStatusCounts = Record<TrackDownloadStatus, number>;

/** What "Download everything" would still send. */
export interface SwitchOnPreview {
  /** Tracks not on the device yet, removed ones included, and their size. */
  tracks: number;
  bytes: number;
}

/** Pages of a device's tracks, with the totals its page shows. */
export interface DeviceDownloads {
  /** The auto-download switch. */
  auto: boolean;
  /** Over every track, whatever the filter. */
  counts: DownloadStatusCounts;
  /** Tracks matching the filter. */
  total: number;
  /** One per range asked for, in the same order. */
  pages: DownloadsPage[];
  switchOn: SwitchOnPreview;
}

/** The rows of one {@link PageRange}. */
export interface DownloadsPage {
  offset: number;
  tracks: DownloadTrack[];
}

/** A run of rows in the filtered list. */
export interface PageRange {
  offset: number;
  /** At most 1000. */
  limit: number;
}

/** Which pages to read, all from one read of the library. */
export interface DownloadsQuery {
  /** Only tracks with this status; all when null. */
  status: TrackDownloadStatus | null;
  /** At most 64. */
  ranges: PageRange[];
}

/** An edit from a device's page. The host stamps it with its clock. */
export type DownloadsEdit =
  | { op: "pin"; trackIds: string[] }
  | { op: "exclude"; trackIds: string[] }
  | { op: "downloadEverything" }
  | { op: "switchOff" };
