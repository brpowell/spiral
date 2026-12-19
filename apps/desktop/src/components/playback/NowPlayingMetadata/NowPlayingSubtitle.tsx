import { Fragment, useMemo } from "react";
import { useTranslation } from "react-i18next";
import { DEFAULT_ARTIST_JOIN_DELIMITER } from "@/lib/artists/artistNames";
import { useTrackGroupKeys } from "@/hooks/useTrackGroupKeys";
import {
  artistLinksForTrack,
  isAlbumInLibrary,
} from "@/lib/tracks/trackNavigation";
import { useLibraryGroups } from "@/store/useLibraryGroupingStore";
import { useNavigationStore } from "@/store/useNavigationStore";
import type { Track } from "@/types/track";
import { ScrollingText } from "@/components/ScrollingText/ScrollingText";

const SUBTITLE_JOIN = " — ";

export function nowPlayingSubtitleText(
  track: Track | undefined,
): string | null {
  if (!track) return null;
  return [track.artist, track.album].filter(Boolean).join(SUBTITLE_JOIN);
}

interface NowPlayingSubtitleProps {
  track: Track | undefined;
  fallback: string;
  interactive?: boolean;
}

export function NowPlayingSubtitle({
  track,
  fallback,
  interactive = true,
}: NowPlayingSubtitleProps) {
  const text = nowPlayingSubtitleText(track) ?? fallback;

  if (!interactive || !track) {
    return (
      <ScrollingText className="now-playing-metadata__subtitle" text={text} />
    );
  }

  return (
    <ScrollingText className="now-playing-metadata__subtitle" text={text}>
      <NowPlayingSubtitleLinks track={track} fallback={fallback} />
    </ScrollingText>
  );
}

function SubtitleLink({
  label,
  ariaLabel,
  onOpen,
}: {
  label: string;
  ariaLabel: string;
  onOpen: () => void;
}) {
  return (
    <button
      type="button"
      className="now-playing-metadata__link"
      aria-label={ariaLabel}
      onClick={(e) => {
        e.stopPropagation();
        onOpen();
      }}
    >
      {label}
    </button>
  );
}

function NowPlayingSubtitleLinks({
  track,
  fallback,
}: {
  track: Track;
  fallback: string;
}) {
  const { t } = useTranslation("playback");
  const openArtist = useNavigationStore((s) => s.openArtist);
  const openAlbum = useNavigationStore((s) => s.openAlbum);
  const groups = useLibraryGroups();
  const keys = useTrackGroupKeys(track);
  const linkableArtistKeys = useMemo(
    () => new Set(groups.performersByKey.keys()),
    [groups],
  );
  const libraryAlbumKeys = useMemo(
    () => new Set(groups.albumsByKey.keys()),
    [groups],
  );

  const artistLinks = track.artist?.trim()
    ? artistLinksForTrack(keys, linkableArtistKeys)
    : [];
  const albumName = track.album?.trim() ?? "";
  const albumLinkable = isAlbumInLibrary(keys, libraryAlbumKeys);

  if (artistLinks.length === 0 && !albumName) {
    return fallback;
  }

  return (
    <>
      {artistLinks.map((link, index) => (
        <Fragment key={`${link.key}-${index}`}>
          {index > 0 ? DEFAULT_ARTIST_JOIN_DELIMITER : null}
          {link.linkable ? (
            <SubtitleLink
              label={link.name}
              ariaLabel={t("nowPlaying.viewArtist", { name: link.name })}
              onOpen={() => openArtist(link.key)}
            />
          ) : (
            link.name
          )}
        </Fragment>
      ))}
      {artistLinks.length > 0 && albumName ? SUBTITLE_JOIN : null}
      {albumName ? (
        albumLinkable ? (
          <SubtitleLink
            label={albumName}
            ariaLabel={t("nowPlaying.viewAlbum", { name: albumName })}
            onOpen={() => keys && openAlbum(keys.albumKey)}
          />
        ) : (
          albumName
        )
      ) : null}
    </>
  );
}
