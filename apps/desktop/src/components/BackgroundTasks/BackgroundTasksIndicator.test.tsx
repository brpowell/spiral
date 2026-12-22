import { act, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it } from "vitest";
import type { ProgressStage } from "@/components/common/StagedProgressBar/StagedProgressBar";
import { useBackgroundTasksStore } from "@/store/useBackgroundTasksStore";
import { BackgroundTasksStack } from "./BackgroundTasksIndicator";

const show = (stages: ProgressStage[], cancelRequested = false) =>
  act(() =>
    useBackgroundTasksStore.setState({
      tasks: [
        {
          id: "1",
          label: "Burning CD",
          detail: "Writing tracks…",
          status: "running",
          createdAt: 0,
          cancelRequested,
          stages,
        },
      ],
    }),
  );

beforeEach(() => void render(<BackgroundTasksStack />));
afterEach(() => act(() => useBackgroundTasksStore.setState({ tasks: [] })));

it("says how far along the current stage is, but only if that's known", () => {
  const prepare = { id: "prepare", weight: 1, done: 1 };
  show([prepare, { id: "burn", weight: 4, done: 0.456 }]);
  expect(screen.getByText("45%")).toBeTruthy();

  show([prepare, { id: "burn", weight: 4, done: 0, waiting: true }]);
  expect(screen.queryByText(/%$/)).toBeNull();

  show([prepare, { id: "burn", weight: 4, done: 0.456 }], true);
  expect(screen.queryByText(/%$/)).toBeNull();
});

it("puts a regular bar's percentage on the line above it", () => {
  const task = {
    id: "1",
    label: "Importing CD",
    status: "running" as const,
    createdAt: 0,
    progressDisplay: "bar" as const,
    progress: { current: 45, total: 100 },
  };
  act(() => useBackgroundTasksStore.setState({ tasks: [task] }));
  const lineOf = () => screen.getByText("45%").parentElement?.textContent;
  expect(lineOf()).toBe("Importing CD45%");
  act(() =>
    useBackgroundTasksStore.setState({
      tasks: [{ ...task, detail: "Track 5 of 11" }],
    }),
  );
  expect(lineOf()).toBe("Track 5 of 1145%");
});

it("gives Cancel the row under the bar, also when it's the only button", () => {
  act(() =>
    useBackgroundTasksStore.setState({
      tasks: [
        {
          id: "1",
          label: "Importing CD",
          status: "running",
          createdAt: 0,
          cancellable: true,
          progressDisplay: "bar",
          progress: { current: 45, total: 100 },
        },
      ],
    }),
  );
  const row = screen.getByRole("button", { name: "Cancel" }).parentElement;
  expect(row?.previousElementSibling).toBe(
    screen.getByRole("progressbar").parentElement,
  );
});
