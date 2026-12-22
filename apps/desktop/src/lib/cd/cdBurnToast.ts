import { BackgroundTaskCancelledError } from "@/lib/activity/backgroundTaskCancel";
import {
  burnErrorText,
  burnStepText,
  burnTimeLeftText,
} from "@/lib/cd/cdBurnText";
import { t } from "@/lib/i18n/i18n";
import {
  cdBurnFailedPayload,
  cdBurnFinishedSettleOptions,
  cdBurnShowAction,
} from "@/lib/toast/toastPayloads";
import {
  useBackgroundTasksStore,
  type BackgroundTaskRunContext,
} from "@/store/useBackgroundTasksStore";
import { isBurnActive, useCdBurnStore } from "@/store/useCdBurnStore";
import type { CdBurnState } from "@/types/cdBurn";

export const CD_BURN_TASK_KEY = "cd-burn";

/** Puts the step a burn is at on its toast. */
export function showBurnStep(ctx: BackgroundTaskRunContext, burn: CdBurnState) {
  ctx.setLabel(burnStepText(burn));
  // The CD page has only Continue for it: the toast says why.
  if (burn.status === "needsDisc") {
    ctx.setDetail(
      burn.discProblem
        ? t("library:cd.burn.screen.needsDiscProblem", {
            problem: burnErrorText(burn.discProblem),
          })
        : t("library:cd.burn.screen.needsDiscBody"),
    );
  } else {
    const timeLeft = burnTimeLeftText(burn);
    if (timeLeft) ctx.setDetail(timeLeft);
    else ctx.clearDetail();
  }
  if (burn.progress == null) ctx.clearProgress();
  else ctx.setProgress(Math.round(burn.progress * 100), 100);
}

/** Resolves with the burn as it ended. */
function followBurn(
  ctx: BackgroundTaskRunContext,
): Promise<CdBurnState | null> {
  return new Promise((resolve) => {
    const follow = (burn: CdBurnState | null) => {
      if (burn && isBurnActive(burn)) {
        showBurnStep(ctx, burn);
        return false;
      }
      resolve(burn);
      return true;
    };
    if (follow(useCdBurnStore.getState().burn)) return;
    const unsubscribe = useCdBurnStore.subscribe(({ burn }, previous) => {
      if (burn !== previous.burn && follow(burn)) unsubscribe();
    });
  });
}

/** Follows the running burn on every page. Does nothing if a toast already does. */
export function showCdBurnToast(): void {
  const { burn } = useCdBurnStore.getState();
  if (!burn) return;
  useBackgroundTasksStore.getState().runInBackground({
    key: CD_BURN_TASK_KEY,
    label: burnStepText(burn),
    cancellable: true,
    progressDisplay: "bar",
    actions: [cdBurnShowAction()],
    run: async (ctx) => {
      const ended = await followBurn(ctx);
      if (!ended) ctx.dismissSilently();
      else if (ended.status === "cancelled") {
        throw new BackgroundTaskCancelledError(
          t(
            ended.error?.discSpoiled
              ? "toasts:burn.cancelledSpoiled"
              : "toasts:burn.cancelled",
          ),
        );
      } else if (ended.status === "failed") {
        ctx.settleAs(
          cdBurnFailedPayload(ended.error, { actions: [cdBurnShowAction()] }),
        );
      } else ctx.settleAs(cdBurnFinishedSettleOptions(ended));
    },
  });
}
