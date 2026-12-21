import { useEffect } from "react";
import { CdBurnDetails } from "@/components/cd/CdBurnDetails/CdBurnDetails";
import { Alert } from "@/components/common/Alert/Alert";
import { Button } from "@/components/common/Button/Button";
import { ProgressBar } from "@/components/common/ProgressBar/ProgressBar";
import { IconCheck, IconWarning } from "@/components/icons";
import {
  burnDiscFate,
  burnDowngradeText,
  burnErrorText,
  burnNeedsAttention,
  burnStepText,
  burnTimeLeftText,
  burnVerificationLines,
} from "@/lib/cd/cdBurnText";
import { t } from "@/lib/i18n/i18n";
import { isBurnActive, useCdBurnStore } from "@/store/useCdBurnStore";
import { useCdStore } from "@/store/useCdStore";
import { useNavigationStore } from "@/store/useNavigationStore";
import type { CdBurnState } from "@/types/cdBurn";
import "./CdBurnView.css";
import "./DetailViewShared.css";

/** Below this the drive is close to running out of audio to write. */
const LOW_BUFFER_PERCENT = 30;

function burnHeading(burn: CdBurnState): string {
  const disc = burn.discTitle || t("library:cd.burn.screen.untitled");
  switch (burn.status) {
    case "running":
    case "needsDisc":
      return burn.pass === "test"
        ? t("library:cd.burn.screen.titleTest", { disc })
        : t("library:cd.burn.screen.title", { disc });
    case "finished": {
      const subject =
        burn.discTitle || t("library:cd.burn.screen.untitledStart");
      return burnNeedsAttention(burn)
        ? t("library:cd.burn.screen.finishedUnsure", { disc: subject })
        : t("library:cd.burn.screen.finished", { disc: subject });
    }
    case "failed":
      return burn.pass === "test"
        ? t("library:cd.burn.screen.failedTest", { disc })
        : t("library:cd.burn.screen.failed", { disc });
    case "cancelled":
      return t("library:cd.burn.screen.cancelled");
  }
}

/** Whether audio reaches the laser in time: what ruined discs before drives could pause. */
function BufferHealth({ burn }: { burn: CdBurnState }) {
  if (!burn.buffer) return null;
  const { drivePercent, ourPercent } = burn.buffer;
  const low = (drivePercent ?? ourPercent) < LOW_BUFFER_PERCENT;
  const text =
    burn.underrunPauses > 0
      ? t("library:cd.burn.buffer.paused", { count: burn.underrunPauses })
      : low
        ? t("library:cd.burn.buffer.low")
        : t("library:cd.burn.buffer.good");
  return (
    <span className="cd-burn__buffer">
      <span
        className="cd-burn__buffer-dot"
        data-health={low || burn.underrunPauses > 0 ? "low" : "good"}
        aria-hidden
      />
      {t("library:cd.burn.buffer.label")}: {text}
    </span>
  );
}

function BurnProgress({ burn }: { burn: CdBurnState }) {
  const timeLeft = burnTimeLeftText(burn);
  const step = burnStepText(burn);
  return (
    <div className="cd-burn__progress">
      <p className="cd-burn__step" role="status">
        {step}
      </p>
      <ProgressBar
        className={
          burn.progress == null ? "cd-burn__bar cd-burn__bar--waiting" : ""
        }
        value={(burn.progress ?? 0) * 100}
        aria-label={step}
        label={
          burn.progress == null
            ? undefined
            : `${Math.round(burn.progress * 100)}%`
        }
      />
      <p className="cd-burn__meta">
        <span>{timeLeft}</span>
        <BufferHealth burn={burn} />
      </p>
      <p className="cd-burn__hint">{t("library:cd.burn.screen.keepRunning")}</p>
    </div>
  );
}

function NeedsDisc({ burn }: { burn: CdBurnState }) {
  return (
    <div className="cd-burn__message">
      <p className="cd-burn__step" role="status">
        {t("library:cd.burn.screen.needsDisc")}
      </p>
      <p>{t("library:cd.burn.screen.needsDiscBody")}</p>
      {burn.discProblem ? (
        <Alert variant="warning">
          {t("library:cd.burn.screen.needsDiscProblem", {
            problem: burnErrorText(burn.discProblem),
          })}
        </Alert>
      ) : null}
    </div>
  );
}

function BurnResult({ burn }: { burn: CdBurnState }) {
  if (burn.verification) {
    return (
      <div className="cd-burn__message">
        <ul className="cd-burn__checks">
          {burnVerificationLines(burn.verification).map(({ id, ok, text }) => (
            <li key={id} data-ok={ok}>
              {ok ? <IconCheck aria-hidden /> : <IconWarning aria-hidden />}
              {text}
            </li>
          ))}
        </ul>
        {burnNeedsAttention(burn) ? (
          <p>{t("library:cd.burn.verification.advice")}</p>
        ) : null}
      </div>
    );
  }
  if (!burn.error) return null;
  const fate = burnDiscFate(burn.error);
  return (
    <div className="cd-burn__message">
      {burn.status === "failed" ? (
        <Alert variant="error">{burnErrorText(burn.error)}</Alert>
      ) : null}
      {fate ? <p>{fate}</p> : null}
    </div>
  );
}

/** Follows a burn from the first check to the checked disc. */
export function CdBurnView() {
  const burn = useCdBurnStore((s) => s.burn);
  const requestCancel = useCdBurnStore((s) => s.requestCancel);
  const continueWithDisc = useCdBurnStore((s) => s.continueWithDisc);
  const dismiss = useCdBurnStore((s) => s.dismiss);
  const drives = useCdStore((s) => s.drives);
  const view = useNavigationStore((s) => s.view);
  const setView = useNavigationStore((s) => s.setView);
  const openCdDrive = useNavigationStore((s) => s.openCdDrive);

  // Nothing to show, for example after Show on an old toast.
  const empty = burn == null;
  useEffect(() => {
    if (empty && useNavigationStore.getState().cdBurnOpen) setView(view);
  }, [empty, setView, view]);
  if (!burn) return null;

  const active = isBurnActive(burn);
  const finish = () => {
    // To the disc it made, unless the drive or its disc is gone.
    if (drives.some((drive) => drive.id === burn.driveId)) {
      openCdDrive(burn.driveId);
    } else setView(view);
    void dismiss();
  };

  return (
    <div className="cd-burn detail-view">
      <div className="detail-view__body">
        <div className="cd-burn__content">
          <h1 className="cd-burn__title">{burnHeading(burn)}</h1>
          <p className="cd-burn__subtitle">
            {[
              t("library:counts.tracks", { count: burn.trackCount }),
              burn.driveName,
            ].join(" · ")}
          </p>

          {burn.status === "running" ? <BurnProgress burn={burn} /> : null}
          {burn.status === "needsDisc" ? <NeedsDisc burn={burn} /> : null}
          {active ? null : <BurnResult burn={burn} />}

          {burn.downgrades.length > 0 ? (
            <div className="cd-burn__downgrades">
              {burn.downgrades.map((downgrade) => {
                const text = burnDowngradeText(downgrade);
                return (
                  <Alert key={text} variant="warning">
                    {text}
                  </Alert>
                );
              })}
            </div>
          ) : null}

          <div className="detail-view__actions">
            {burn.status === "needsDisc" ? (
              <Button size="sm" onClick={() => void continueWithDisc()}>
                {t("library:cd.burn.screen.continue")}
              </Button>
            ) : null}
            {active ? (
              <Button
                variant="secondary"
                size="sm"
                disabled={!burn.canCancel || burn.cancelling}
                onClick={requestCancel}
              >
                {burn.cancelling
                  ? t("library:cd.burn.screen.cancelling")
                  : t("library:cd.burn.screen.cancel")}
              </Button>
            ) : (
              <Button size="sm" onClick={finish}>
                {t("library:cd.burn.screen.done")}
              </Button>
            )}
          </div>

          <CdBurnDetails burn={burn} />
        </div>
      </div>
    </div>
  );
}
