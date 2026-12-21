import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { burnError } from "@/lib/cd/cdBurnTestState";
import { CdBurnAlerts } from "./CdBurnAlerts";

describe("CdBurnAlerts", () => {
  it("shows nothing when the list fits", () => {
    const { container } = render(
      <CdBurnAlerts usedSeconds={600} freeSeconds={4800} />,
    );
    expect(container).toBeEmptyDOMElement();
  });

  it("warns when the list is too long for the disc", () => {
    render(<CdBurnAlerts usedSeconds={4860} freeSeconds={4800} />);
    expect(screen.getByRole("alert")).toHaveTextContent(
      "The track list is 1m too long for this disc.",
    );
  });

  it("says what the drive will drop", () => {
    render(
      <CdBurnAlerts
        usedSeconds={600}
        freeSeconds={4800}
        writeCapabilities={{ sessionAtOnce: true, cdText: false }}
      />,
    );
    expect(screen.getByRole("alert")).toHaveTextContent(
      "This drive can't write CD-Text.",
    );
  });

  it("says why the drive can't burn, and not what it would drop", () => {
    render(
      <CdBurnAlerts
        usedSeconds={600}
        freeSeconds={4800}
        writeCapabilities={{ sessionAtOnce: false, cdText: false }}
        driveError={burnError({
          code: "driveCantBurn",
          retry: "none",
          discSpoiled: false,
        })}
      />,
    );
    expect(screen.getByRole("alert")).toHaveTextContent(
      "This drive can't burn CDs.",
    );
  });

  it("names a track that is too short for a CD", () => {
    render(
      <CdBurnAlerts
        usedSeconds={600}
        freeSeconds={4800}
        listProblem={{ kind: "trackTooShort", number: 3 }}
      />,
    );
    expect(screen.getByRole("alert")).toHaveTextContent(
      "Track 3 is shorter than 4 seconds",
    );
  });

  it("says nothing while the free space is unknown", () => {
    const { container } = render(
      <CdBurnAlerts usedSeconds={600} freeSeconds={null} />,
    );
    expect(container).toBeEmptyDOMElement();
  });
});
