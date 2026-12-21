import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { CdBurnStatus } from "./CdBurnStatus";

describe("CdBurnStatus", () => {
  it("shows the bar and nothing else when the list fits", () => {
    render(<CdBurnStatus usedSeconds={600} freeSeconds={4800} />);
    expect(
      screen.getByRole("list", { name: "Disc space" }),
    ).toBeInTheDocument();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });

  it("warns when the list is too long for the disc", () => {
    render(<CdBurnStatus usedSeconds={4860} freeSeconds={4800} />);
    expect(screen.getByRole("alert")).toHaveTextContent(
      "1m too long for this disc",
    );
  });

  it("says what the drive will drop", () => {
    render(
      <CdBurnStatus
        usedSeconds={600}
        freeSeconds={4800}
        writeCapabilities={{ sessionAtOnce: true, cdText: false }}
      />,
    );
    expect(screen.getByRole("alert")).toHaveTextContent(
      "This drive can't write CD-Text.",
    );
  });

  it("says nothing about the drive until it has been asked", () => {
    render(<CdBurnStatus usedSeconds={600} freeSeconds={null} />);
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(screen.queryByRole("list")).not.toBeInTheDocument();
  });
});
