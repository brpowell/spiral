import { Alert } from "@/components/common/Alert/Alert";
import { Button } from "@/components/common/Button/Button";
import { ProgressBar } from "@/components/common/ProgressBar/ProgressBar";
import { IconCheck, IconWarning } from "@/components/icons";
import {
  burnDiscFate,
  burnDowngradeText,
  burnErrorText,
  burnNeedsAttention,
  burnSpeedLabel,
  burnStepText,
  burnTimeLeftText,
  burnVerificationLines,
} from "@/lib/cd/cdBurnText";
import { t } from "@/lib/i18n/i18n";
import { isBurnActive, useCdBurnStore } from "@/store/useCdBurnStore";
import type { CdBurnState } from "@/types/cdBurn";
import "./CdBurnStatus.css";

/** Below this the drive is close to running out of audio to write. */
const LOW_BUFFER_PERCENT = 30;

/** The CD page's title while it burns, and after. */
export function burnHeading(burn: CdBurnState): string {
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
    <span className="cd-burn-status__buffer">
      <span
        className="cd-burn-status__buffer-dot"
        data-health={low || burn.underrunPauses > 0 ? "low" : "good"}
        aria-hidden
      />
      {t("library:cd.burn.buffer.label")}: {text}
    </span>
  );
}

function BurnProgress({ burn }: { burn: CdBurnState }) {
  const step = burnStepText(burn);
  const facts = [
    burnTimeLeftText(burn),
    burn.speed ? burnSpeedLabel(burn.speed.actual) : null,
  ].filter(Boolean);
  return (
    <div className="cd-burn-status__progress">
      <p className="cd-burn-status__step" role="status">
        {step}
      </p>
      <ProgressBar
        className={
          burn.progress == null
            ? "cd-burn-status__bar cd-burn-status__bar--waiting"
            : ""
        }
        value={(burn.progress ?? 0) * 100}
        aria-label={step}
        label={
          burn.progress == null
            ? undefined
            : `${Math.round(burn.progress * 100)}%`
        }
      />
      <p className="cd-burn-status__meta">
        <span>{facts.join(" · ")}</span>
        <BufferHealth burn={burn} />
      </p>
      <p className="cd-burn-status__hint">
        {t("library:cd.burn.screen.keepRunning")}
      </p>
    </div>
  );
}

function NeedsDisc({ burn }: { burn: CdBurnState }) {
  return (
    <div className="cd-burn-status__message">
      <p className="cd-burn-status__step" role="status">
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
      <div className="cd-burn-status__message">
        <ul className="cd-burn-status__checks">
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
    <div className="cd-burn-status__message">
      {burn.status === "failed" ? (
        <Alert variant="error">{burnErrorText(burn.error)}</Alert>
      ) : null}
      {fate ? <p>{fate}</p> : null}
    </div>
  );
}

/**
 * A burn on the CD page, from the first check to the checked disc: in place of
 * the Burn button, while the track list shows each track's progress.
 */
export function CdBurnStatus({
  burn,
  onDone,
}: {
  burn: CdBurnState;
  /** After the burn: back to the drive's page as it is now. */
  onDone: () => void;
}) {
  const requestCancel = useCdBurnStore((s) => s.requestCancel);
  const continueWithDisc = useCdBurnStore((s) => s.continueWithDisc);
  const active = isBurnActive(burn);

  return (
    <div className="cd-burn-status">
      {burn.status === "running" ? <BurnProgress burn={burn} /> : null}
      {burn.status === "needsDisc" ? <NeedsDisc burn={burn} /> : null}
      {active ? null : <BurnResult burn={burn} />}

      {burn.downgrades.length > 0 ? (
        <div className="cd-burn-status__downgrades">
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
          <Button size="sm" onClick={onDone}>
            {t("library:cd.burn.screen.done")}
          </Button>
        )}
      </div>
    </div>
  );
}
