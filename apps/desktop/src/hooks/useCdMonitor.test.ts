// @vitest-environment happy-dom
import { act, renderHook } from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vitest";
import { burnState } from "@/lib/cd/cdBurnTestState";
import { useCdBurnStore } from "@/store/useCdBurnStore";
import { useCdStore } from "@/store/useCdStore";
import { useNavigationStore } from "@/store/useNavigationStore";
import { useCdMonitor } from "./useCdMonitor";

const page = () => useNavigationStore.getState().cdDriveId;
const discOut = () => act(() => useCdStore.setState({ drives: [] }));

beforeEach(() => {
  useCdBurnStore.setState(useCdBurnStore.getInitialState());
  useCdStore.setState({
    drives: [{ id: "disk6", name: "Burner", hasDisc: true }],
    init: vi.fn(async () => () => {}),
  });
  useNavigationStore.getState().openCdDrive("disk6");
});

it("closes the page of a disc that was ejected", () => {
  renderHook(useCdMonitor);
  expect(page()).toBe("disk6");
  discOut();
  expect(page()).toBeNull();
});

it("keeps the page while its burn waits for the disc, until that ends", () => {
  const waiting = burnState({ pass: "test", status: "needsDisc" });
  useCdBurnStore.setState({ burn: waiting });
  renderHook(useCdMonitor);
  discOut();
  expect(page()).toBe("disk6");

  act(() =>
    useCdBurnStore.setState({ burn: { ...waiting, status: "cancelled" } }),
  );
  expect(page()).toBeNull();
});

it("closes it when another drive is the one burning", () => {
  useCdBurnStore.setState({ burn: burnState({ driveId: "disk7" }) });
  renderHook(useCdMonitor);
  discOut();
  expect(page()).toBeNull();
});

it("keeps a finished burn's page until its disc is ejected", () => {
  const burn = burnState();
  useCdBurnStore.setState({ burn });
  renderHook(useCdMonitor);
  discOut();
  const finished = burnState({ status: "finished" });
  act(() =>
    useCdBurnStore.setState({
      burn: finished,
      completed: { burn: finished, groups: [] },
    }),
  );
  expect(page()).toBe("disk6");

  act(() =>
    useCdStore.setState({
      drives: [{ id: "disk6", name: "Burner", hasDisc: true }],
    }),
  );
  expect(page()).toBe("disk6");
  discOut();
  expect(page()).toBeNull();
});
