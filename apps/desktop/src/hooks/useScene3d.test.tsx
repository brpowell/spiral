import { act, render } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useScene3d } from "./useScene3d";

const scene = { dispose: vi.fn() };
type Mount = Parameters<typeof useScene3d<typeof scene>>[0];

function Host({ mount }: { mount: Mount }) {
  const { hostRef } = useScene3d(mount);
  return <div ref={hostRef} />;
}

beforeEach(() => {
  vi.clearAllMocks();
  vi.useFakeTimers();
  vi.stubGlobal("WebGL2RenderingContext", class {});
});
afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

const pass = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));

it("waits for the page to fade in, but only the first time", async () => {
  const first = vi.fn(() => Promise.resolve(scene));
  const { rerender } = render(<Host mount={first} />);
  await pass(200);
  expect(first).not.toHaveBeenCalled();
  await pass(200);
  expect(first).toHaveBeenCalledTimes(1);

  const second = vi.fn(() => Promise.resolve(scene));
  rerender(<Host mount={second} />);
  expect(scene.dispose).toHaveBeenCalledTimes(1);
  expect(second).toHaveBeenCalledTimes(1);
});

it("never mounts on a page that was left before it faded in", async () => {
  const mount = vi.fn(() => Promise.resolve(scene));
  const { unmount } = render(<Host mount={mount} />);
  await pass(100);
  unmount();
  await pass(1000);
  expect(mount).not.toHaveBeenCalled();
});
