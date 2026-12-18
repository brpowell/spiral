import { render, screen, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { SegmentedBar, type BarSegment } from "./SegmentedBar";

const parts: BarSegment[] = [
  { id: "a", label: "Music", value: 25, valueLabel: "25 GB", color: "red" },
  { id: "b", label: "Other", value: 50, valueLabel: "50 GB", color: "gray" },
  { id: "c", label: "Free", value: 25, valueLabel: "25 GB" },
];

function sizes(container: HTMLElement): string[] {
  return [
    ...container.querySelectorAll<HTMLElement>(".segmented-bar__segment"),
  ].map((segment) => segment.style.getPropertyValue("--segment-size"));
}

describe("SegmentedBar", () => {
  it("sizes each colored segment as its share of the whole", () => {
    const { container } = render(
      <SegmentedBar label="Storage" segments={parts} />,
    );
    expect(sizes(container)).toEqual(["25%", "50%"]);
  });

  it("names every segment and its value, the empty one included", () => {
    render(<SegmentedBar label="Storage" segments={parts} />);
    const key = screen.getByRole("list", { name: "Storage" });
    expect(
      within(key)
        .getAllByRole("listitem")
        .map((item) => item.textContent),
    ).toEqual(["Music 25 GB", "Other 50 GB", "Free 25 GB"]);
  });

  it("leaves the rest of a larger total empty", () => {
    const { container } = render(
      <SegmentedBar label="Storage" segments={parts} total={200} />,
    );
    expect(sizes(container)).toEqual(["12.5%", "25%"]);
  });

  it("fits segments that add up to more than the total", () => {
    const { container } = render(
      <SegmentedBar label="Storage" segments={parts} total={10} />,
    );
    expect(sizes(container)).toEqual(["25%", "50%"]);
  });

  it("draws nothing for a segment with no value", () => {
    const { container } = render(
      <SegmentedBar
        label="Storage"
        segments={[
          { ...parts[0], value: 0 },
          { ...parts[1], value: Number.NaN },
        ]}
      />,
    );
    expect(sizes(container)).toEqual([]);
  });

  it("leaves a segment with no value out of the key", () => {
    render(
      <SegmentedBar
        label="Storage"
        segments={[
          { ...parts[0], value: 0, valueLabel: "0 byte" },
          ...parts.slice(1),
        ]}
      />,
    );
    const key = screen.getByRole("list", { name: "Storage" });
    expect(
      within(key)
        .getAllByRole("listitem")
        .map((item) => item.textContent),
    ).toEqual(["Other 50 GB", "Free 25 GB"]);
  });
});
