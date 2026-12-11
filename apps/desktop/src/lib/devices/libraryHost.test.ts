import { describe, expect, it } from "vitest";
import {
  describeDevicesCommandError,
  describeLibraryHostError,
  formatCountdown,
  formatDeviceTime,
  isLibraryHostError,
  sortDevices,
} from "./libraryHost";

describe("describeLibraryHostError", () => {
  it("says what went wrong for each kind", () => {
    expect(describeLibraryHostError({ kind: "portInUse", port: 47474 })).toBe(
      "Port 47474 is in use by another app. Quit that app, then turn this off and on again.",
    );
    expect(
      describeLibraryHostError({ kind: "devicesInUse", path: "/x/devices.db" }),
    ).toMatch(/Another program has Spiral's paired devices open/);
    expect(
      describeLibraryHostError({
        kind: "libraryMissing",
        path: "/Music/Spiral/Library.db",
      }),
    ).toBe(
      "Spiral can't find the library database at /Music/Spiral/Library.db.",
    );
    expect(
      describeLibraryHostError({
        kind: "insecureFolder",
        path: "/x/host",
        reason: "Run chmod 700 /x/host.",
      }),
    ).toMatch(/another user could change it\. Run chmod 700 \/x\/host\.$/);
    expect(describeLibraryHostError({ kind: "other", message: "boom" })).toBe(
      "Spiral couldn't start: boom",
    );
    expect(describeLibraryHostError({ kind: "disabled" })).toBe(
      "Devices aren't available in this version of Spiral.",
    );
  });
});

describe("describeDevicesCommandError", () => {
  it("describes host errors, errors and anything else", () => {
    expect(isLibraryHostError({ kind: "portInUse", port: 1 })).toBe(true);
    expect(isLibraryHostError({ kind: "disabled" })).toBe(true);
    expect(isLibraryHostError({ kind: "nope" })).toBe(false);
    expect(isLibraryHostError("portInUse")).toBe(false);
    expect(describeDevicesCommandError({ kind: "portInUse", port: 9 })).toMatch(
      /^Port 9 /,
    );
    expect(describeDevicesCommandError(new Error("bad"))).toBe("bad");
    expect(describeDevicesCommandError("worse")).toBe("worse");
  });
});

describe("formatDeviceTime", () => {
  it("formats a date and time, or a dash for nonsense", () => {
    const when = Date.UTC(2026, 2, 3, 12, 0);
    expect(formatDeviceTime(when, "en-US")).toMatch(/Mar 3, 2026/);
    expect(formatDeviceTime(Number.NaN, "en-US")).toBe("—");
  });
});

describe("Connect a device helpers", () => {
  it("describes the errors Connect a device can meet", () => {
    expect(describeLibraryHostError({ kind: "notRunning" })).toMatch(
      /Allow devices on the same network to connect/,
    );
    expect(isLibraryHostError({ kind: "noAddresses" })).toBe(true);
    expect(describeDevicesCommandError({ kind: "noAddresses" })).toMatch(
      /no network connection/,
    );
  });

  it("formats the countdown as m:ss, rounding up and never negative", () => {
    expect(formatCountdown(120_000)).toBe("2:00");
    expect(formatCountdown(64_001)).toBe("1:05");
    expect(formatCountdown(500)).toBe("0:01");
    expect(formatCountdown(-3_000)).toBe("0:00");
  });
});

describe("sortDevices", () => {
  const device = (name: string, pairedAtMs = 0) => ({
    id: name,
    name,
    pairedAtMs,
    lastSeenAtMs: null,
    lastSyncedAtMs: null,
    lastSyncedRev: null,
    supportsDownloads: false,
    freeBytes: null,
    totalBytes: null,
    shape: null,
  });
  const names = (list: string[]) =>
    sortDevices(list.map((name) => device(name))).map((d) => d.name);

  it("puts a numbered name's latest first, the unnumbered one last", () => {
    expect(names(["iPhone", "iPhone (2)", "iPhone (3)"])).toEqual([
      "iPhone (3)",
      "iPhone (2)",
      "iPhone",
    ]);
  });

  it("sorts by name, ignoring case, and numbers past 9 as numbers", () => {
    expect(
      names([
        "Kitchen iPad",
        "iPhone",
        "iphone (10)",
        "iPhone (9)",
        "Apple TV",
      ]),
    ).toEqual([
      "Apple TV",
      "iphone (10)",
      "iPhone (9)",
      "iPhone",
      "Kitchen iPad",
    ]);
  });

  it("keeps the same name in pairing order, newest first", () => {
    const sorted = sortDevices([device("Phone", 1), device("Phone", 2)]);
    expect(sorted.map((d) => d.pairedAtMs)).toEqual([2, 1]);
  });
});
