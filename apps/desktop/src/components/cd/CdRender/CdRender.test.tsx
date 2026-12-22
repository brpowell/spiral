import { act, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { burnState } from "@/lib/cd/cdBurnTestState";
import type { CdBurnState } from "@/types/cdBurn";
import { CdRender } from "./CdRender";
import { mountCdScene } from "./cdScene";

const scene = { update: vi.fn(), dispose: vi.fn() };
vi.mock("./cdScene", () => ({ mountCdScene: vi.fn(() => scene) }));

beforeEach(() => {
  vi.clearAllMocks();
  vi.stubGlobal("WebGL2RenderingContext", class {});
});
afterEach(() => {
  vi.unstubAllGlobals();
});

const disc = (burn: CdBurnState | null) => (
  <CdRender burn={burn} fallback={<p>Plain icon</p>} />
);
const drawn = () => act(() => vi.dynamicImportSettled());

it("spins and fills up with the burn, without being drawn again", async () => {
  const { rerender, unmount } = render(disc(null));
  await drawn();
  expect(mountCdScene).toHaveBeenCalledWith(
    expect.anything(),
    expect.objectContaining({ state: { spinning: false, written: 0 } }),
  );
  rerender(disc(burnState({ progress: 0.5 })));
  expect(scene.update).toHaveBeenLastCalledWith({
    spinning: true,
    written: 0.5,
  });
  rerender(disc(burnState({ status: "needsDisc", pass: "test" })));
  expect(scene.update).toHaveBeenLastCalledWith({
    spinning: false,
    written: 0,
  });
  expect(mountCdScene).toHaveBeenCalledTimes(1);
  unmount();
  expect(scene.dispose).toHaveBeenCalledTimes(1);
});

it("shows the fallback when it can't be drawn", async () => {
  vi.mocked(mountCdScene).mockReturnValueOnce(null);
  render(disc(null));
  await drawn();
  expect(screen.getByText("Plain icon")).toBeInTheDocument();
});
