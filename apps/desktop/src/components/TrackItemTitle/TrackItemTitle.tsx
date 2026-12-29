import { memo } from "react";
import { EntityArt } from "@/components/EntityArt/EntityArt";
import { Tooltip } from "@/components/common/Tooltip/Tooltip";
import { IconInfo } from "@/components/icons";
import type { Track } from "@/types/track";
import "./TrackItemTitle.css";

export interface TrackItemTitleProps {
  track: Track;
  showAlbumArt?: boolean;
  className?: string;
  /** Marks the title, and says why on hover. */
  note?: string;
}

function TrackItemTitleComponent({
  track,
  showAlbumArt = false,
  className = "",
  note,
}: TrackItemTitleProps) {
  return (
    <span
      className={[
        "track-item-title",
        showAlbumArt && "track-item-title--with-art",
        className,
      ]
        .filter(Boolean)
        .join(" ")}
    >
      {showAlbumArt ? (
        <EntityArt
          artPath={track.artPath}
          alt=""
          className="track-item-title__art album-art--row"
          variant="row"
        />
      ) : null}
      <span className="track-item-title__text" title={track.title}>
        {track.title}
      </span>
      {note ? (
        <Tooltip content={note} describeTrigger={false}>
          <span className="track-item-title__note" role="img" aria-label={note}>
            <IconInfo aria-hidden />
          </span>
        </Tooltip>
      ) : null}
    </span>
  );
}

export const TrackItemTitle = memo(
  TrackItemTitleComponent,
  (prev, next) =>
    prev.track === next.track &&
    prev.showAlbumArt === next.showAlbumArt &&
    prev.className === next.className &&
    prev.note === next.note,
);
