import { AlertConfirmation } from "@/components/common/AlertConfirmation/AlertConfirmation";
import { t } from "@/lib/i18n/i18n";
import { useCdBurnStore } from "@/store/useCdBurnStore";

/** Asked only when cancelling would leave a disc that's no good for anything. */
export function CdBurnCancelDialog() {
  const open = useCdBurnStore((s) => s.cancelPromptOpen);
  const resolve = useCdBurnStore((s) => s.resolveCancelPrompt);
  return (
    <AlertConfirmation
      open={open}
      onClose={() => void resolve(false)}
      title={t("dialogs:cdBurnCancel.title")}
      cancelLabel={t("dialogs:cdBurnCancel.keep")}
      confirmLabel={t("dialogs:cdBurnCancel.confirm")}
      onConfirm={() => resolve(true)}
    >
      {t("dialogs:cdBurnCancel.body")}
    </AlertConfirmation>
  );
}
