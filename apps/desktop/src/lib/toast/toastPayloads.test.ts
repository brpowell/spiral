import { describe, expect, it } from "vitest";
import {
  devicePairedPayload,
  deviceHostFailedPayload,
  deviceReconnectedPayload,
  removedFilesUnreachablePayload,
  sourceScanPayload,
} from "./toastPayloads";

const none = {
  added: 0,
  updated: 0,
  moved: 0,
  missing: 0,
  restored: 0,
  failed: 0,
};

describe("sourceScanPayload", () => {
  it("lists only what changed", () => {
    expect(
      sourceScanPayload("Music", { ...none, added: 4, missing: 2 }),
    ).toMatchObject({
      label: "“Music” scanned",
      detail: "4 added, 2 missing",
      status: "success",
    });
  });

  it("says so when nothing changed", () => {
    expect(sourceScanPayload("Music", none).detail).toBe("No changes");
  });

  it("warns when files couldn't be read", () => {
    expect(
      sourceScanPayload("Music", { ...none, restored: 3, failed: 1 }),
    ).toMatchObject({ detail: "3 found again, 1 failed", status: "warning" });
  });
});

describe("removedFilesUnreachablePayload", () => {
  it("says nothing when every file was handled", () => {
    expect(removedFilesUnreachablePayload(0)).toBeNull();
  });

  it("warns that files in an offline folder were left alone", () => {
    expect(removedFilesUnreachablePayload(1)).toMatchObject({
      label: "Couldn't send a file to the trash",
      status: "warning",
    });
    expect(removedFilesUnreachablePayload(3)?.label).toBe(
      "Couldn't send 3 files to the trash",
    );
  });
});

describe("devicePairedPayload", () => {
  it("names the device under a success title", () => {
    expect(devicePairedPayload("Kitchen iPad")).toEqual({
      key: "device-paired",
      label: "Device paired",
      detail: "Kitchen iPad",
    });
  });

  it("leaves the detail out without a name", () => {
    expect(devicePairedPayload(null)).toEqual({
      key: "device-paired",
      label: "Device paired",
    });
  });
});

describe("deviceReconnectedPayload", () => {
  it("names the device that found this computer again", () => {
    expect(deviceReconnectedPayload("Kitchen iPad")).toEqual({
      key: "device-reconnected",
      label: "Device reconnected",
      detail: "Kitchen iPad",
    });
    expect(deviceReconnectedPayload(null)).toEqual({
      key: "device-reconnected",
      label: "Device reconnected",
    });
  });
});

describe("deviceHostFailedPayload", () => {
  it("gives the known cause and its fix as the detail", () => {
    expect(deviceHostFailedPayload({ kind: "portInUse", port: 47474 })).toEqual(
      {
        key: "device-host-error",
        label: "Devices can't connect",
        detail:
          "Port 47474 is in use by another app. Quit that app, then turn this off and on again.",
      },
    );
  });

  it("keeps an unexpected error's raw message out of the toast", () => {
    const payload = deviceHostFailedPayload({
      kind: "other",
      message: "os error 13: permission denied",
    });
    expect(payload.detail).toBe(
      "Spiral couldn't start listening for devices. Turn it off and on again.",
    );
    expect(JSON.stringify(payload)).not.toContain("os error");
  });
});
