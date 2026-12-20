import { getIntlLocale } from "@/lib/i18n/appLocale";
import { t, tUnchecked } from "@/lib/i18n/i18n";

const MINUTE_MS = 60 * 1000;
const HOUR_MS = 60 * MINUTE_MS;
const DAY_MS = 24 * HOUR_MS;
const WEEK_MS = 7 * DAY_MS;

/** "July 5th", plus the year when it isn't `nowMs`'s: "July 5th, 2025". */
function formatCalendarDate(date: Date, nowMs: number): string {
  const locale = getIntlLocale();
  const day = date.getDate();
  const ordinal = new Intl.PluralRules(locale, { type: "ordinal" }).select(day);
  const monthDay = tUnchecked(`common:relativeDate.monthDay.${ordinal}`, {
    month: new Intl.DateTimeFormat(locale, { month: "long" }).format(date),
    day,
  });
  const year = date.getFullYear();
  if (year === new Date(nowMs).getFullYear()) return monthDay;
  return t("common:relativeDate.withYear", { date: monthDay, year });
}

/**
 * A friendly date, worded to follow a phrase such as "Last synced": "just now",
 * "5 minutes ago", "2 hours ago", "4 days ago", then "July 5th" from a week on.
 *
 * In a component, use `useRelativeDate`, which keeps the text current.
 */
export function formatRelativeDate(
  whenMs: number,
  nowMs: number = Date.now(),
): string {
  const date = new Date(whenMs);
  if (Number.isNaN(date.getTime())) return "—";

  const elapsedMs = nowMs - whenMs;
  // Clocks can disagree slightly, so a moment ahead is still "just now".
  if (Math.abs(elapsedMs) < MINUTE_MS) return t("common:relativeDate.justNow");
  if (elapsedMs < 0 || elapsedMs >= WEEK_MS) {
    return formatCalendarDate(date, nowMs);
  }

  const ago = (unitMs: number, unit: Intl.RelativeTimeFormatUnit) =>
    new Intl.RelativeTimeFormat(getIntlLocale()).format(
      -Math.floor(elapsedMs / unitMs),
      unit,
    );
  if (elapsedMs < HOUR_MS) return ago(MINUTE_MS, "minute");
  if (elapsedMs < DAY_MS) return ago(HOUR_MS, "hour");
  return ago(DAY_MS, "day");
}
