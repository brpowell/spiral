import { act, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { burnState } from "@/lib/cd/cdBurnTestState";
import type { CdBurnState } from "@/types/cdBurn";
import { CdRender } from "./CdRender";
import { mountCdScene } from "./cdScene";

const scene = { update: vi.fn(), setPrint: vi.fn(), dispose: vi.fn() };
vi.mock("@/lib/scheduling", () => ({ afterViewSwap: () => Promise.resolve() }));
vi.mock("./cdScene", () => ({ mountCdScene: vi.fn(() => scene) }));

beforeEach(() => {
  vi.clearAllMocks();
  vi.stubGlobal("WebGL2RenderingContext", class {});
});
afterEach(() => {
  vi.unstubAllGlobals();
});

const disc = (
  burn: CdBurnState | null,
  capacitySectors: number | null = 359_849,
  rewritable = false,
) => (
  <CdRender
    burn={burn}
    capacitySectors={capacitySectors}
    rewritable={rewritable}
    fallback={<p>Plain icon</p>}
  />
);
const drawn = () => act(() => vi.dynamicImportSettled());

it("spins and fills up with the burn, without being drawn again", async () => {
  const { rerender, unmount } = render(disc(null));
  await drawn();
  expect(mountCdScene).toHaveBeenCalledWith(
    expect.anything(),
    expect.objectContaining({
      state: { spinning: false, written: 0, done: false },
    }),
  );
  rerender(disc(burnState({ progress: 0.5 })));
  expect(scene.update).toHaveBeenLastCalledWith({
    spinning: true,
    written: 0.5,
    done: false,
  });
  rerender(disc(burnState({ status: "needsDisc", pass: "test" })));
  expect(scene.update).toHaveBeenLastCalledWith({
    spinning: false,
    written: 0,
    done: false,
  });
  // The disc is back.
  rerender(disc(burnState({ pass: "test", phase: { name: "checking" } })));
  expect(scene.update).toHaveBeenLastCalledWith({
    spinning: true,
    written: 0,
    done: false,
  });
  expect(mountCdScene).toHaveBeenCalledTimes(1);
  unmount();
  expect(scene.dispose).toHaveBeenCalledTimes(1);
});

it("spins only once the audio is prepared", async () => {
  const { rerender } = render(disc(burnState({ phase: { name: "checking" } })));
  await drawn();
  expect(mountCdScene).toHaveBeenCalledWith(
    expect.anything(),
    expect.objectContaining({
      state: { spinning: false, written: 0, done: false },
    }),
  );
  const spinsIn = (name: CdBurnState["phase"]["name"]) => {
    rerender(disc(burnState({ phase: { name } })));
    return scene.update.mock.lastCall?.[0].spinning;
  };
  // Nothing changes, so the scene hears nothing.
  expect(spinsIn("preparingAudio")).not.toBe(true);
  // The check before the burn itself.
  expect(spinsIn("checking")).toBe(true);
  expect(spinsIn("leadIn")).toBe(true);
  expect(spinsIn("verifying")).toBe(true);
});

it.each([
  ["passed", true],
  ["failed", false],
] as const)("celebrates only a good disc (%s)", async (trackList, done) => {
  const { rerender } = render(disc(burnState()));
  await drawn();
  const verification = { trackList, cdText: trackList, audio: "skipped" };
  rerender(
    disc(
      burnState({
        status: "finished",
        verification: verification as CdBurnState["verification"],
      }),
    ),
  );
  expect(scene.update).toHaveBeenLastCalledWith(
    expect.objectContaining({ spinning: false, done }),
  );
});

it("prints the disc's own type and size, and keeps them while it burns", async () => {
  const { rerender } = render(disc(null, 333_000, true));
  await drawn();
  expect(mountCdScene).toHaveBeenCalledWith(
    expect.anything(),
    expect.objectContaining({
      print: { type: "CD-RW", capacity: "650 MB  ·  74 min" },
    }),
  );
  rerender(disc(null));
  expect(scene.setPrint).toHaveBeenLastCalledWith({
    type: "CD-R",
    capacity: "700 MB  ·  80 min",
  });
  scene.setPrint.mockClear();
  rerender(disc(burnState(), null));
  expect(scene.setPrint).not.toHaveBeenCalled();
});

it("shows the fallback when it can't be drawn", async () => {
  vi.mocked(mountCdScene).mockReturnValueOnce(null);
  render(disc(null));
  await drawn();
  expect(screen.getByText("Plain icon")).toBeInTheDocument();
});
