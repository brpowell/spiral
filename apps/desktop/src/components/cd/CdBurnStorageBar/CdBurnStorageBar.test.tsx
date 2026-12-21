import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { CdBurnStorageBar } from "./CdBurnStorageBar";

function key() {
  return screen
    .getByRole("list", { name: "Disc space" })
    .textContent?.replace(/\s+/g, " ");
}

describe("CdBurnStorageBar", () => {
  it("shows the list and what's left, in hours and minutes", () => {
    render(<CdBurnStorageBar usedSeconds={17 * 60} freeSeconds={4797} />);
    expect(key()).toContain("Burn list 17m");
    expect(key()).toContain("Free 1h 2m");
    expect(key()).not.toContain("Over");
  });

  it("shows how far over a list that doesn't fit is", () => {
    render(<CdBurnStorageBar usedSeconds={90 * 60} freeSeconds={80 * 60} />);
    expect(key()).toContain("Over 10m");
    expect(key()).not.toContain("Free");
  });
});
