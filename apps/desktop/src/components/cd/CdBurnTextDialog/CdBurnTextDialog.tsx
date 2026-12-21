import { useEffect, useRef, useState } from "react";
import { EditorDiscardOverlay } from "@/components/EditorDiscardOverlay/EditorDiscardOverlay";
import { EditorSaveButton } from "@/components/EditorSaveButton/EditorSaveButton";
import { FormField } from "@/components/common/Field/Field";
import {
  Modal,
  ModalBody,
  ModalFooter,
  ModalHeader,
  ModalHeaderMain,
  ModalTitle,
} from "@/components/common/Modal/Modal";
import { TextInput } from "@/components/common/TextInput/TextInput";
import { useEditorDiscardPrompt } from "@/hooks/useEditorDiscardPrompt";
import { useFocusTrap } from "@/hooks/useFocusTrap";
import { defaultBurnDiscText } from "@/lib/cd/burnList";
import { t } from "@/lib/i18n/i18n";
import { useCdBurnListStore } from "@/store/useCdBurnListStore";
import "@/components/TrackEditor/TrackEditor.css";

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

/** An edit that matches the default, or is left empty, goes back to it. */
function override(value: string, fallback: string | null): string | null {
  const trimmed = value.trim();
  return trimmed === "" || trimmed === (fallback ?? "") ? null : trimmed;
}

/**
 * The disc's CD-Text for this burn: its title and artist. Saved to the burn
 * list, never the library.
 */
export function CdBurnTextDialog({
  open,
  onClose,
}: {
  open: boolean;
  onClose: () => void;
}) {
  const dialogRef = useRef<HTMLDivElement>(null);
  const setDiscCdText = useCdBurnListStore((s) => s.setDiscCdText);
  const [draft, setDraft] = useState<Draft>(draftFromStore);
  const [initial, setInitial] = useState<Draft>(draft);

  useFocusTrap(dialogRef, open);

  const hasChanges =
    draft.title.trim() !== initial.title.trim() ||
    draft.performer.trim() !== initial.performer.trim();
  const {
    discardPrompt,
    setDiscardPrompt,
    requestClose,
    handleBackdropClick,
    dismissDiscardPrompt,
  } = useEditorDiscardPrompt(hasChanges, onClose);

  // Each open starts from what the list holds now.
  const [wasOpen, setWasOpen] = useState(open);
  if (open !== wasOpen) {
    setWasOpen(open);
    if (open) {
      const next = draftFromStore();
      setDraft(next);
      setInitial(next);
      setDiscardPrompt(false);
    }
  }

  // Focus the title and select it, so it can be retyped right away.
  useEffect(() => {
    if (!open) return;
    const input = dialogRef.current?.querySelector("input");
    input?.focus();
    input?.select();
  }, [open]);

  const save = () => {
    const defaults = defaultBurnDiscText(useCdBurnListStore.getState().groups);
    setDiscCdText({
      discTitle: override(draft.title, defaults.title),
      discPerformer: override(draft.performer, defaults.performer),
    });
    onClose();
  };

  const onEnter = (e: React.KeyboardEvent) => {
    if (e.key !== "Enter") return;
    e.preventDefault();
    if (hasChanges) save();
  };

  return (
    <Modal
      open={open}
      onClose={handleBackdropClick}
      size="editor"
      fitContent
      panelClassName="track-editor-modal track-editor-modal--compact"
      panelRef={dialogRef}
      labelledBy="cd-burn-text-title"
    >
      {open ? (
        <>
          <div className="track-editor-modal__content">
            <div
              className="track-editor-modal__main"
              inert={discardPrompt || undefined}
            >
              <ModalHeader>
                <ModalHeaderMain>
                  <ModalTitle id="cd-burn-text-title">
                    {t("library:cd.burn.editCd")}
                  </ModalTitle>
                </ModalHeaderMain>
              </ModalHeader>
              <ModalBody>
                <div className="track-editor__fields">
                  <FormField label={t("library:cd.burn.discTitle")}>
                    <TextInput
                      aria-label={t("library:cd.burn.discTitle")}
                      value={draft.title}
                      onChange={(e) =>
                        setDraft({ ...draft, title: e.target.value })
                      }
                      onKeyDown={onEnter}
                    />
                  </FormField>
                  <FormField label={t("library:cd.burn.discPerformer")}>
                    <TextInput
                      aria-label={t("library:cd.burn.discPerformer")}
                      value={draft.performer}
                      onChange={(e) =>
                        setDraft({ ...draft, performer: e.target.value })
                      }
                      onKeyDown={onEnter}
                    />
                  </FormField>
                </div>
              </ModalBody>
            </div>

            <ModalFooter
              fade
              inert={discardPrompt || undefined}
              onCancel={requestClose}
              cancelLabel={t("common:cancel")}
            >
              <EditorSaveButton
                saving={false}
                label={t("common:save")}
                onClick={save}
                disabled={!hasChanges || discardPrompt}
              />
            </ModalFooter>
          </div>

          <EditorDiscardOverlay
            open={discardPrompt}
            description={t("library:cd.burn.discardCd")}
            onKeepEditing={dismissDiscardPrompt}
            onDiscard={onClose}
          />
        </>
      ) : null}
    </Modal>
  );
}
