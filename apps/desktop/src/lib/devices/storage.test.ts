import { describe, expect, it } from "vitest";
import { deviceStorage } from "./storage";

describe("deviceStorage", () => {
  it("splits the storage into this library's tracks, the rest and free", () => {
    expect(
      deviceStorage({ totalBytes: 100, freeBytes: 40 }, [
        { status: "downloaded", fileSize: 5 },
        { status: "outOfDate", fileSize: 3 },
        { status: "removing", fileSize: 2 },
        { status: "removing", fileSize: null },
        // Not on the device.
        { status: "queued", fileSize: 50 },
        { status: "notDownloaded", fileSize: 50 },
      ]),
    ).toEqual({ total: 100, spiral: 10, other: 50, free: 40 });
  });

  it("is null until the device says how much it has", () => {
    expect(deviceStorage({ totalBytes: null, freeBytes: 40 }, [])).toBeNull();
    expect(deviceStorage({ totalBytes: 100, freeBytes: null }, [])).toBeNull();
    expect(deviceStorage({ totalBytes: 0, freeBytes: 0 }, [])).toBeNull();
  });

  it("stays within the device's own numbers when the two disagree", () => {
    expect(
      deviceStorage({ totalBytes: 100, freeBytes: 95 }, [
        { status: "downloaded", fileSize: 20 },
      ]),
    ).toEqual({ total: 100, spiral: 5, other: 0, free: 95 });
    expect(deviceStorage({ totalBytes: 100, freeBytes: 120 }, [])).toEqual({
      total: 100,
      spiral: 0,
      other: 0,
      free: 100,
    });
  });
});
