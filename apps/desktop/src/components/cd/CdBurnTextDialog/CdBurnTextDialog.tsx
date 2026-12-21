import { useId, useState } from "react";
import { Button } from "@/components/common/Button/Button";
import { FormField } from "@/components/common/Field/Field";
import {
  Modal,
  ModalBody,
  ModalFooter,
  ModalHeader,
  ModalTitle,
} from "@/components/common/Modal/Modal";
import { TextInput } from "@/components/common/TextInput/TextInput";
import {
  burnTrackPerformer,
  burnTrackTitle,
  defaultBurnDiscText,
  type BurnTrack,
} from "@/lib/cd/burnList";
import { t } from "@/lib/i18n/i18n";
import { useCdBurnListStore } from "@/store/useCdBurnListStore";
import "./CdBurnTextDialog.css";

interface Draft {
  discTitle: string;
  discPerformer: string;
  /** By entry id. */
  tracks: Record<string, { title: string; performer: string }>;
}

function draftFromStore(): Draft {
  const { groups, discTitle, discPerformer } = useCdBurnListStore.getState();
  const defaults = defaultBurnDiscText(groups);
  const tracks: Draft["tracks"] = {};
  for (const track of groups.flatMap((group) => group.tracks)) {
    tracks[track.entryId] = {
      title: burnTrackTitle(track),
      performer: burnTrackPerformer(track) ?? "",
    };
  }
  return {
    discTitle: discTitle ?? defaults.title ?? "",
    discPerformer: discPerformer ?? defaults.performer ?? "",
    tracks,
  };
}

/** An edit that matches the default, or is left empty, goes back to it. */
function override(value: string, fallback: string | null): string | null {
  const trimmed = value.trim();
  return trimmed === "" || trimmed === (fallback ?? "") ? null : trimmed;
}

/** CD-Text for this burn: the disc's title and artist, and each track's. */
export function CdBurnTextDialog({
  open,
  onClose,
}: {
  open: boolean;
  onClose: () => void;
}) {
  const titleId = useId();
  const groups = useCdBurnListStore((s) => s.groups);
  const setDiscCdText = useCdBurnListStore((s) => s.setDiscCdText);
  const setTrackCdText = useCdBurnListStore((s) => s.setTrackCdText);
  const [draft, setDraft] = useState<Draft>(draftFromStore);
  // Each open starts from what the list holds now.
  const [wasOpen, setWasOpen] = useState(open);
  if (open !== wasOpen) {
    setWasOpen(open);
    if (open) setDraft(draftFromStore());
  }

  const tracks = groups.flatMap((group) => group.tracks);

  const setTrack = (
    track: BurnTrack,
    patch: Partial<Draft["tracks"][string]>,
  ) =>
    setDraft((current) => ({
      ...current,
      tracks: {
        ...current.tracks,
        [track.entryId]: { ...current.tracks[track.entryId], ...patch },
      },
    }));

  const save = () => {
    const defaults = defaultBurnDiscText(groups);
    setDiscCdText({
      discTitle: override(draft.discTitle, defaults.title),
      discPerformer: override(draft.discPerformer, defaults.performer),
    });
    for (const track of tracks) {
      const edit = draft.tracks[track.entryId];
      if (!edit) continue;
      setTrackCdText(track.entryId, {
        cdTextTitle: override(edit.title, track.title),
        cdTextPerformer: override(edit.performer, track.artist),
      });
    }
    onClose();
  };

  return (
    <Modal open={open} onClose={onClose} size="md" labelledBy={titleId}>
      <ModalHeader>
        <ModalTitle id={titleId}>{t("library:cd.burn.editTitle")}</ModalTitle>
      </ModalHeader>
      <ModalBody>
        <div className="cd-burn-text">
          <p className="cd-burn-text__hint">
            {t("library:cd.burn.cdTextHint")}
          </p>
          <div className="cd-burn-text__disc">
            <FormField label={t("library:cd.burn.discTitle")}>
              <TextInput
                aria-label={t("library:cd.burn.discTitle")}
                value={draft.discTitle}
                onChange={(e) =>
                  setDraft({ ...draft, discTitle: e.target.value })
                }
              />
            </FormField>
            <FormField label={t("library:cd.burn.discPerformer")}>
              <TextInput
                aria-label={t("library:cd.burn.discPerformer")}
                value={draft.discPerformer}
                onChange={(e) =>
                  setDraft({ ...draft, discPerformer: e.target.value })
                }
              />
            </FormField>
          </div>
          {tracks.length > 0 ? (
            <>
              <h3 className="cd-burn-text__heading">
                {t("library:cd.burn.tracksHeading")}
              </h3>
              <ol className="cd-burn-text__tracks">
                {tracks.map((track, index) => {
                  const edit = draft.tracks[track.entryId];
                  return (
                    <li key={track.entryId} className="cd-burn-text__track">
                      <span className="cd-burn-text__number">{index + 1}</span>
                      <TextInput
                        aria-label={t("library:cd.burn.trackTitleAria", {
                          number: index + 1,
                        })}
                        placeholder={track.title}
                        value={edit?.title ?? ""}
                        onChange={(e) =>
                          setTrack(track, { title: e.target.value })
                        }
                      />
                      <TextInput
                        aria-label={t("library:cd.burn.trackPerformerAria", {
                          number: index + 1,
                        })}
                        placeholder={track.artist ?? ""}
                        value={edit?.performer ?? ""}
                        onChange={(e) =>
                          setTrack(track, { performer: e.target.value })
                        }
                      />
                    </li>
                  );
                })}
              </ol>
            </>
          ) : null}
        </div>
      </ModalBody>
      <ModalFooter onCancel={onClose} cancelLabel={t("common:cancel")}>
        <Button variant="primary" onClick={save}>
          {t("common:save")}
        </Button>
      </ModalFooter>
    </Modal>
  );
}
