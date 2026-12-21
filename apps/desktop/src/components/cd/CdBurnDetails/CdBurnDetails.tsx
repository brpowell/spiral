import { Disclosure } from "@/components/common/Disclosure/Disclosure";
import {
  burnLogText,
  burnSpeedLabel,
  burnTextChangeLines,
} from "@/lib/cd/cdBurnText";
import { formatTime } from "@/lib/format/format";
import { t } from "@/lib/i18n/i18n";
import type { CdBurnPass, CdBurnState } from "@/types/cdBurn";
import "./CdBurnDetails.css";

/** The log with what each line says; a phase reads differently in a test burn. */
function logLines(burn: CdBurnState): { time: string; text: string }[] {
  let pass: CdBurnPass = burn.testFirst ? "test" : "burn";
  return burn.log.map(({ atMs, event }) => {
    if (event.kind === "pass") pass = event.pass;
    return { time: formatTime(atMs / 1000), text: burnLogText(event, pass) };
  });
}

/** What someone wants to know about a burn when they look closer. */
export function CdBurnDetails({ burn }: { burn: CdBurnState }) {
  const textChanges = burnTextChangeLines(burn.textChanges);
  return (
    <Disclosure
      label={t("library:cd.burn.screen.details")}
      className="cd-burn-details"
      panelClassName="cd-burn-details__panel"
    >
      <dl className="cd-burn-details__facts">
        <dt>{t("library:cd.burn.screen.speed")}</dt>
        <dd>
          {burn.speed
            ? burnSpeedLabel(burn.speed.actual)
            : t("library:cd.burn.screen.speedUnknown")}
        </dd>
      </dl>
      {textChanges.length > 0 ? (
        <section>
          <h3 className="cd-burn-details__heading">
            {t("library:cd.burn.screen.changedText")}
          </h3>
          <ul className="cd-burn-details__changes">
            {textChanges.map((line) => (
              <li key={line}>{line}</li>
            ))}
          </ul>
        </section>
      ) : null}
      <section>
        <h3 className="cd-burn-details__heading">
          {t("library:cd.burn.screen.log")}
        </h3>
        <ol className="cd-burn-details__log">
          {logLines(burn).map(({ time, text }, index) => (
            <li key={index}>
              <time>{time}</time>
              <span>{text}</span>
            </li>
          ))}
        </ol>
      </section>
    </Disclosure>
  );
}
