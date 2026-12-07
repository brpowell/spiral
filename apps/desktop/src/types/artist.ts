import type { Track } from "./track";

/** An artist as the UI shows it, grouped in Rust (`spiral-grouping`). */
export interface Artist {
  /** The crate's artist key: an identity (it owns the artist's portrait). */
  key: string;
  /** The name to show: translated text for the unknown artist. */
  name: string;
  /** False for the unknown artist. */
  known: boolean;
  artPath: string | null;
  /** In library order. */
  tracks: Track[];
}
