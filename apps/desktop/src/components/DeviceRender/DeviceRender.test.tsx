import { act, render } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { DeviceRender } from "./DeviceRender";
import { mountDeviceScene } from "./deviceScene";

const scene = {
  setSyncPercent: vi.fn(),
  setAwake: vi.fn(),
  dispose: vi.fn(),
};

vi.mock("@/lib/scheduling", () => ({ afterViewSwap: () => Promise.resolve() }));
vi.mock("./deviceScene", () => ({ mountDeviceScene: vi.fn(() => scene) }));

beforeEach(() => {
  vi.clearAllMocks();
  vi.stubGlobal("WebGL2RenderingContext", class {});
});

afterEach(() => {
  vi.unstubAllGlobals();
});

const at = (connected: boolean) => (
  <DeviceRender shape={null} syncPercent={null} connected={connected} />
);

it("sleeps and wakes with the connection, without being drawn again", async () => {
  const { rerender } = render(at(true));
  await act(async () => {
    await vi.dynamicImportSettled();
  });
  expect(mountDeviceScene).toHaveBeenCalledWith(
    expect.anything(),
    expect.objectContaining({ awake: true }),
  );
  rerender(at(false));
  expect(scene.setAwake).toHaveBeenLastCalledWith(false);
  rerender(at(true));
  expect(scene.setAwake).toHaveBeenLastCalledWith(true);
  expect(mountDeviceScene).toHaveBeenCalledTimes(1);
});

it("starts asleep for a device that's away, and cleans up", async () => {
  const { unmount } = render(at(false));
  await act(async () => {
    await vi.dynamicImportSettled();
  });
  expect(mountDeviceScene).toHaveBeenCalledWith(
    expect.anything(),
    expect.objectContaining({ awake: false }),
  );
  unmount();
  expect(scene.dispose).toHaveBeenCalledTimes(1);
});
