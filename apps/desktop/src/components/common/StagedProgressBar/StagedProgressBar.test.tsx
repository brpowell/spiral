import { render, screen } from "@testing-library/react";
import { expect, it } from "vitest";
import { StagedProgressBar } from "./StagedProgressBar";

it("draws every stage, and pulses the one it can't measure", () => {
  render(
    <StagedProgressBar
      label="Burning CD"
      stages={[
        { id: "a", weight: 1, done: 1 },
        { id: "b", weight: 4, done: 0, waiting: true },
        { id: "c", weight: 2, done: 0.25 },
      ]}
    />,
  );
  const bar = screen.getByRole("progressbar", { name: "Burning CD" });
  expect(bar.getAttribute("aria-valuenow")).toBe("1");
  expect(bar.getAttribute("aria-valuemax")).toBe("3");
  const stages = [...bar.children] as HTMLElement[];
  expect(
    stages.map(({ style }) => style.getPropertyValue("--stage-done")),
  ).toEqual(["100%", "0%", "25%"]);
  expect(
    stages.map(({ className }) => className.includes("--waiting")),
  ).toEqual([false, true, false]);
});
