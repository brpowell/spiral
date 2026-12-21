import { useRef } from "react";
import { Button } from "@/components/common/Button/Button";
import {
  Modal,
  ModalBody,
  ModalFooter,
  ModalHeader,
  ModalTitle,
} from "@/components/common/Modal/Modal";
import { useFocusTrap } from "@/hooks/useFocusTrap";
import { t, type TranslationKey } from "@/lib/i18n/i18n";
import { useCdBurnStore } from "@/store/useCdBurnStore";
import type { CdBurnState } from "@/types/cdBurn";

function consequence(burn: CdBurnState | null): TranslationKey {
  if (burn && !burn.canCancel) return "dialogs:cdBurnQuit.finishing";
  if (burn?.cancelSpoilsDisc) return "dialogs:cdBurnQuit.spoils";
  if (burn?.phase.name === "verifying") return "dialogs:cdBurnQuit.verifying";
  return "dialogs:cdBurnQuit.harmless";
}

/**
 * Shown when something asked Spiral to quit in the middle of a burn. Says what
 * that does to the disc, and stays up until the drive has let go of it.
 */
export function CdBurnQuitDialog() {
  const open = useCdBurnStore((s) => s.quitPromptOpen);
  const burn = useCdBurnStore((s) => s.burn);
  const quitting = useCdBurnStore((s) => s.quitting);
  const resolve = useCdBurnStore((s) => s.resolveQuitPrompt);
  const panelRef = useRef<HTMLDivElement>(null);
  useFocusTrap(panelRef, open);

  return (
    <Modal
      open={open}
      onClose={() => void resolve(false)}
      dismissible={!quitting}
      size="sm"
      panelRef={panelRef}
      labelledBy="cd-burn-quit-title"
    >
      <ModalHeader>
        <ModalTitle id="cd-burn-quit-title">
          {t("dialogs:cdBurnQuit.title")}
        </ModalTitle>
      </ModalHeader>
      <ModalBody>
        <p role="status">
          {t(quitting ? "dialogs:cdBurnQuit.stopping" : consequence(burn))}
        </p>
      </ModalBody>
      <ModalFooter>
        <Button
          variant="secondary"
          disabled={quitting}
          onClick={() => void resolve(false)}
        >
          {t("dialogs:cdBurnQuit.keep")}
        </Button>
        <Button
          variant="danger"
          disabled={quitting}
          onClick={() => void resolve(true)}
        >
          {t(
            burn && !burn.canCancel
              ? "dialogs:cdBurnQuit.confirmFinishing"
              : "dialogs:cdBurnQuit.confirm",
          )}
        </Button>
      </ModalFooter>
    </Modal>
  );
}
