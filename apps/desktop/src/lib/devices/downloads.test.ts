import { describe, expect, it } from "vitest";
import {
  canRemoveTrack,
  canSendTrack,
  DOWNLOAD_STATUSES,
  isOnDevice,
} from "./downloads";
import { formatStorageSize } from "@/lib/format/formatBytes";

describe("formatStorageSize", () => {
  it("uses decimal units, as phones report storage", () => {
    expect(formatStorageSize(0, "en-US")).toBe("0 byte");
    expect(formatStorageSize(950_000, "en-US")).toBe("950 kB");
    expect(formatStorageSize(6_240_000_000, "en-US")).toBe("6.2 GB");
    expect(formatStorageSize(20_000_000_000, "en-US")).toBe("20 GB");
    expect(formatStorageSize(1_500_000_000_000, "en-US")).toBe("1.5 TB");
  });
});

describe("what a selected track can do", () => {
  it("sends tracks off the device and removes tracks on it", () => {
    const send = DOWNLOAD_STATUSES.filter(canSendTrack);
    const remove = DOWNLOAD_STATUSES.filter(canRemoveTrack);
    expect(send).toEqual(["removing", "notDownloaded"]);
    expect(remove).toEqual(["downloaded", "queued", "outOfDate"]);
  });
});

describe("isOnDevice", () => {
  it("is a file on the device now, current or older", () => {
    expect(DOWNLOAD_STATUSES.filter(isOnDevice)).toEqual([
      "downloaded",
      "outOfDate",
    ]);
  });
});
