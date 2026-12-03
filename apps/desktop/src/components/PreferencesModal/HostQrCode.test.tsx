import { act, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { QrMatrix } from "@/types/libraryHost";
import { HostQrCode } from "./HostQrCode";

/** 21 modules, dark at a finder corner, under the logo and at the far corner. */
const matrix: QrMatrix = {
  size: 21,
  modules: Array.from(
    { length: 21 * 21 },
    (_, i) => i === 0 || i === 10 * 21 + 10 || i === 440,
  ),
  logo: { x: 8, y: 8, size: 5 },
};

function renderCode() {
  render(<HostQrCode matrix={matrix} label="Connection code" />);
  return screen.getByRole("img", { name: "Connection code" });
}

describe("HostQrCode", () => {
  it("draws the data modules, leaving out the finders and the logo's square", () => {
    const qr = renderCode();
    expect(qr.getAttribute("viewBox")).toBe("0 0 31 31");
    // Only the far corner's module, past the 2-module quiet zone, the card's half and the margin's 2.5.
    const dots = qr.querySelectorAll(".host-qr__dot");
    expect(dots).toHaveLength(1);
    expect(dots[0]).toHaveAttribute("cx", "25.5");
    expect(qr.querySelectorAll(".host-qr__eye")).toHaveLength(3);
  });

  it("turns the brandmark in the logo's square, at the still mark's size", () => {
    const mark = renderCode().querySelector(".host-qr__logo .host-qr__mark");
    // The still mark is 3 modules (the square, less a module each side) and
    // 681.5 of the loader's 780 units.
    const side = (3 * 780) / 681.5;
    expect(Number(mark?.getAttribute("width"))).toBeCloseTo(side);
    expect(Number(mark?.getAttribute("x")) + side / 2).toBeCloseTo(15.5);
    expect(Number(mark?.getAttribute("y")) + side / 2).toBeCloseTo(15.5);
    expect(mark).not.toHaveAttribute("role");
  });

  describe("without the motion bundle's loader", () => {
    const loader = window.Spiral?.LogoLoader;
    afterEach(() => {
      if (window.Spiral) window.Spiral.LogoLoader = loader;
    });

    it("shows the still brandmark, inset by a module", () => {
      if (window.Spiral) window.Spiral.LogoLoader = undefined;
      const logo = renderCode().querySelector(".host-qr__logo svg");
      expect(logo).not.toHaveClass("host-qr__mark");
      expect(logo).toHaveAttribute("x", "14");
      expect(logo).toHaveAttribute("y", "14");
      expect(logo).toHaveAttribute("width", "3");
    });
  });

  it("turns the brandmark once while the code draws in, then rests it on the mark", () => {
    vi.useFakeTimers();
    try {
      const controller = {
        element: document.createElementNS("http://www.w3.org/2000/svg", "svg"),
        seek: vi.fn(),
        pause: vi.fn(),
        destroy: vi.fn(),
      };
      const mount = vi.fn(() => controller);
      const loader = window.Spiral?.LogoLoader;
      window.Spiral = { ...window.Spiral!, LogoLoader: { mount } as never };
      try {
        const { unmount } = render(
          <HostQrCode matrix={matrix} label="Connection code" />,
        );
        // Two of the loader's 1.1 s beats over the reveal's 1.32 s.
        expect(mount).toHaveBeenCalledWith(
          expect.any(Element),
          expect.objectContaining({ speed: 2200 / 1320 }),
        );
        act(() => vi.advanceTimersByTime(1319));
        expect(controller.pause).not.toHaveBeenCalled();
        act(() => vi.advanceTimersByTime(1));
        expect(controller.seek).toHaveBeenCalledWith(2);
        expect(controller.pause).toHaveBeenCalled();
        unmount();
        expect(controller.destroy).toHaveBeenCalled();
      } finally {
        window.Spiral!.LogoLoader = loader;
      }
    } finally {
      vi.useRealTimers();
    }
  });

  it("reveals the modules along a spiral, in order out from the middle", () => {
    const dot = renderCode().querySelector<SVGElement>(".host-qr__dot");
    // The far corner is last, or nearly.
    expect(parseFloat(dot?.style.animationDelay ?? "")).toBeGreaterThan(700);
  });

  it("keeps the code the same size, whatever the card adds", () => {
    const qr = renderCode();
    // 15rem for the code and its quiet zone: 25 of the 31 modules.
    expect(qr.style.getPropertyValue("--host-qr-scale")).toBe(String(31 / 25));
  });

  it("raises the card on a visible edge with a drop shadow", () => {
    const qr = renderCode();
    const edge = qr.querySelector(".host-qr__edge");
    const card = qr.querySelector(".host-qr__card");
    // The edge sits under the face and shows below it.
    expect(edge?.nextElementSibling).toBe(card);
    expect(Number(edge?.getAttribute("y"))).toBeGreaterThan(
      Number(card?.getAttribute("y")),
    );
    const id = edge?.getAttribute("filter")?.match(/^url\(#(.+)\)$/)?.[1];
    expect(
      id && qr.querySelector(`filter[id="${id}"] feDropShadow`),
    ).toBeTruthy();
  });
});
