import { BackgroundTaskCancelledError } from "@/lib/activity/backgroundTaskCancel";
import { trackBurnStages } from "@/lib/cd/burnStages";
import { burnErrorText, burnStepText } from "@/lib/cd/cdBurnText";
import { t } from "@/lib/i18n/i18n";
import {
  cdBurnEjectAction,
  cdBurnFailedPayload,
  cdBurnFinishedSettleOptions,
  cdBurnShowAction,
} from "@/lib/toast/toastPayloads";
import {
  useBackgroundTasksStore,
  type BackgroundTaskRunContext,
} from "@/store/useBackgroundTasksStore";
import { isBurnActive, useCdBurnStore } from "@/store/useCdBurnStore";
import type { CdBurnError, CdBurnState } from "@/types/cdBurn";

export const CD_BURN_TASK_KEY = "cd-burn";

/** Puts each step of one burn on its toast. */
export function burnStepShower(
  ctx: BackgroundTaskRunContext,
): (burn: CdBurnState) => void {
  const stages = trackBurnStages();
  let ejectable: string | null = null;
  return (burn) => {
    showBurnText(ctx, burn);
    const wrongDiscIn = refusedDisc(burn) ? burn.driveId : null;
    if (wrongDiscIn !== ejectable) {
      ejectable = wrongDiscIn;
      ctx.setActions([
        ...(ejectable != null ? [cdBurnEjectAction(ejectable)] : []),
        cdBurnShowAction(),
      ]);
    }
    ctx.setStages(stages(burn));
  };
}

/** Why the disc in the drive can't be burned after the test burn, if there is one. */
function refusedDisc(burn: CdBurnState): CdBurnError | null {
  if (burn.status !== "needsDisc") return null;
  return burn.discProblem?.code === "noDisc" ? null : burn.discProblem;
}

function refusedDiscText(problem: CdBurnError): string {
  return problem.code === "discNotBlank"
    ? t("library:cd.burn.screen.needsDiscNotBlank")
    : burnErrorText(problem);
}

function showBurnText(ctx: BackgroundTaskRunContext, burn: CdBurnState) {
  if (burn.status === "needsDisc") {
    // The CD page has only Continue for it: the toast says why.
    const problem = refusedDisc(burn);
    ctx.setLabel(t("library:cd.burn.screen.needsDisc"));
    ctx.setDetail(
      problem
        ? refusedDiscText(problem)
        : t("library:cd.burn.screen.needsDiscBody"),
    );
  } else {
    ctx.setLabel(t("toasts:burn.running"));
    ctx.setDetail(burnStepText(burn));
  }
}

/** Resolves with the burn as it ended. */
function followBurn(
  ctx: BackgroundTaskRunContext,
): Promise<CdBurnState | null> {
  const showStep = burnStepShower(ctx);
  return new Promise((resolve) => {
    const follow = (burn: CdBurnState | null) => {
      if (burn && isBurnActive(burn)) {
        showStep(burn);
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
    label: t("toasts:burn.running"),
    cancellable: true,
    actions: [cdBurnShowAction()],
    run: async (ctx) => {
      const ended = await followBurn(ctx);
      if (!ended) ctx.dismissSilently();
      else if (ended.status === "cancelled") {
        throw new BackgroundTaskCancelledError(t("toasts:burn.cancelled"), {
          detail: ended.error?.discSpoiled
            ? t("library:cd.burn.spoiled.other")
            : undefined,
        });
      } else if (ended.status === "failed") {
        ctx.settleAs(
          cdBurnFailedPayload(ended.error, { actions: [cdBurnShowAction()] }),
        );
      } else ctx.settleAs(cdBurnFinishedSettleOptions(ended));
    },
  });
}
