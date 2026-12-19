import type { Track } from "./track";

/** An album as the UI shows it, grouped in Rust (`spiral-grouping`). */
export interface Album {
  /** The crate's album key: an identity, never shown. */
  key: string;
  /** The title to show: translated text for the unknown album. */
  title: string;
  /** False for the unknown album (tracks with no album tag). */
  titleKnown: boolean;
  /** The album artist to show: translated text for the unknown artist. */
  artist: string;
  /** False when the album artist is unknown. */
  artistKnown: boolean;
  /** The album's discography artist key. */
  artistKey: string;
  year: number | null;
  artPath: string | null;
  /** In album order. */
  tracks: Track[];
}
