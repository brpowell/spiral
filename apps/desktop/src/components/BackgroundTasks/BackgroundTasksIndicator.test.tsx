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
