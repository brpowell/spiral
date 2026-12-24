import { useEffect, useMemo, useRef, useState } from "react";
import { Alert } from "@/components/common/Alert/Alert";
import { AutocompleteInput } from "@/components/common/AutocompleteInput/AutocompleteInput";
import { Button } from "@/components/common/Button/Button";
import { FormField } from "@/components/common/Field/Field";
import {
  Modal,
  ModalBody,
  ModalFooter,
  ModalHeader,
  ModalHeaderMain,
  ModalTitle,
} from "@/components/common/Modal/Modal";
import { IconDisc2, IconWarning } from "@/components/icons";
import { useFocusTrap } from "@/hooks/useFocusTrap";
import { collectArtistNameSuggestions } from "@/lib/artists/artistNameSuggestions";
import { defaultBurnDiscText } from "@/lib/cd/burnList";
import { t } from "@/lib/i18n/i18n";
import { collectAlbumSuggestions } from "@/lib/tracks/trackFieldSuggestions";
import { useCdBurnListStore } from "@/store/useCdBurnListStore";
import { usePlayerStore } from "@/store/usePlayerStore";
import "@/components/TrackEditor/TrackEditor.css";
import "./CdBurnDialog.css";

interface Draft {
  title: string;
  performer: string;
}

function draftFromStore(): Draft {
  const { groups, discTitle, discPerformer } = useCdBurnListStore.getState();
  const defaults = defaultBurnDiscText(groups);
  return {
    title: discTitle ?? defaults.title ?? "",
    performer: discPerformer ?? defaults.performer ?? "",
  };
}

/** An entry that matches the default, or is left empty, goes back to it. */
function override(value: string, fallback: string | null): string | null {
  const trimmed = value.trim();
  return trimmed === "" || trimmed === (fallback ?? "") ? null : trimmed;
}

/**
 * Before a burn: the disc's title and artist for CD-Text, which suggest the
 * library's albums and artists but take anything, and a warning to keep the
 * computer awake. The text is saved to the burn list, never the library.
 */
export function CdBurnDialog({
  open,
  onClose,
  onBurn,
  burnDisabled = false,
}: {
  open: boolean;
  onClose: () => void;
  onBurn: () => void;
  burnDisabled?: boolean;
}) {
  const dialogRef = useRef<HTMLDivElement>(null);
  const setDiscCdText = useCdBurnListStore((s) => s.setDiscCdText);
  const library = usePlayerStore((s) => s.library);
  const albumSuggestions = useMemo(
    () => (open ? collectAlbumSuggestions(library) : []),
    [open, library],
  );
  const artistSuggestions = useMemo(
    () => (open ? collectArtistNameSuggestions(library) : []),
    [open, library],
  );
  const [draft, setDraft] = useState<Draft>(draftFromStore);

  useFocusTrap(dialogRef, open);

  // Each open starts from what the list holds now.
  const [wasOpen, setWasOpen] = useState(open);
  if (open !== wasOpen) {
    setWasOpen(open);
    if (open) setDraft(draftFromStore());
  }

  // Focus the title and select it, so it can be retyped right away.
  useEffect(() => {
    if (!open) return;
    const input = dialogRef.current?.querySelector("input");
    input?.focus();
    input?.select();
  }, [open]);

  const burn = () => {
    const defaults = defaultBurnDiscText(useCdBurnListStore.getState().groups);
    setDiscCdText({
      discTitle: override(draft.title, defaults.title),
      discPerformer: override(draft.performer, defaults.performer),
    });
    onClose();
    onBurn();
  };

  return (
    <Modal
      open={open}
      onClose={onClose}
      size="editor"
      fitContent
      panelClassName="track-editor-modal track-editor-modal--compact cd-burn-dialog"
      panelRef={dialogRef}
      labelledBy="cd-burn-dialog-title"
    >
      {open ? (
        <div className="track-editor-modal__content">
          <div className="track-editor-modal__main">
            <ModalHeader>
              <ModalHeaderMain>
                <ModalTitle id="cd-burn-dialog-title">
                  {t("library:cd.burn.dialog.title")}
                </ModalTitle>
              </ModalHeaderMain>
            </ModalHeader>
            <ModalBody>
              <div className="track-editor__fields">
                <FormField label={t("library:cd.burn.discTitle")}>
                  <AutocompleteInput
                    aria-label={t("library:cd.burn.discTitle")}
                    value={draft.title}
                    suggestions={albumSuggestions}
                    openOnFocus={false}
                    onChange={(e) =>
                      setDraft({ ...draft, title: e.target.value })
                    }
                  />
                </FormField>
                <FormField label={t("library:cd.burn.discPerformer")}>
                  <AutocompleteInput
                    aria-label={t("library:cd.burn.discPerformer")}
                    value={draft.performer}
                    suggestions={artistSuggestions}
                    openOnFocus={false}
                    onChange={(e) =>
                      setDraft({ ...draft, performer: e.target.value })
                    }
                  />
                </FormField>
              </div>
              <Alert
                variant="warning"
                icon={<IconWarning />}
                className="cd-burn-dialog__warning"
              >
                {t("library:cd.burn.dialog.keepAwake")}
              </Alert>
            </ModalBody>
          </div>

          <ModalFooter fade onCancel={onClose} cancelLabel={t("common:cancel")}>
            <Button variant="primary" disabled={burnDisabled} onClick={burn}>
              <IconDisc2 />
              {t("library:cd.burn.burn")}
            </Button>
          </ModalFooter>
        </div>
      ) : null}
    </Modal>
  );
}
