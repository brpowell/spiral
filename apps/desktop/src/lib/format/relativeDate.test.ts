import { afterEach, describe, expect, it } from "vitest";
import { setAppLocale } from "@/lib/i18n/i18n";
import { formatRelativeDate } from "./relativeDate";

const SECOND = 1000;
const MINUTE = 60 * SECOND;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

// Local time, as the calendar dates are.
const now = new Date(2026, 6, 20, 12).getTime();
const ago = (ms: number) => formatRelativeDate(now - ms, now);
const on = (year: number, month: number, day: number) =>
  formatRelativeDate(new Date(year, month - 1, day, 12).getTime(), now);

describe("formatRelativeDate", () => {
  afterEach(() => setAppLocale("en"));

  it.each([
    [0, "just now"],
    [59 * SECOND, "just now"],
    [-30 * SECOND, "just now"],
    [MINUTE, "1 minute ago"],
    [59 * MINUTE, "59 minutes ago"],
    [HOUR, "1 hour ago"],
    [2 * HOUR, "2 hours ago"],
    [DAY - 1, "23 hours ago"],
    [DAY, "1 day ago"],
    [4 * DAY, "4 days ago"],
    [7 * DAY - 1, "6 days ago"],
    [7 * DAY, "July 13th"],
  ])("formats %d ms ago as %s", (elapsed, expected) => {
    expect(ago(elapsed)).toBe(expected);
  });

  it.each([
    [1, "July 1st"],
    [2, "July 2nd"],
    [3, "July 3rd"],
    [5, "July 5th"],
    [11, "July 11th"],
    [12, "July 12th"],
  ])("gives day %d its ordinal", (day, expected) => {
    expect(on(2026, 7, day)).toBe(expected);
  });

  it("gives teens and twenties their ordinals", () => {
    expect(on(2026, 6, 13)).toBe("June 13th");
    expect(on(2026, 6, 21)).toBe("June 21st");
    expect(on(2026, 6, 22)).toBe("June 22nd");
    expect(on(2026, 6, 23)).toBe("June 23rd");
  });

  it("adds the year when it isn't this one", () => {
    expect(on(2025, 7, 5)).toBe("July 5th, 2025");
  });

  it("gives a future date as a date", () => {
    expect(on(2026, 7, 25)).toBe("July 25th");
  });

  it("shows a dash for an invalid date", () => {
    expect(formatRelativeDate(Number.NaN, now)).toBe("—");
  });

  it("follows the app locale", async () => {
    await setAppLocale("de");
    expect(ago(0)).toBe("gerade eben");
    expect(ago(2 * HOUR)).toBe("vor 2 Stunden");
    expect(on(2026, 7, 5)).toBe("5. Juli");
    expect(on(2025, 7, 5)).toBe("5. Juli 2025");
  });
});
