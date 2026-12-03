import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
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
    expect(qr.getAttribute("viewBox")).toBe("0 0 33 33");
    // Only the far corner's module, past the 2-module quiet zone and the glow's 4.
    const dots = qr.querySelectorAll(".host-qr__dot");
    expect(dots).toHaveLength(1);
    expect(dots[0]).toHaveAttribute("cx", "26.5");
    expect(qr.querySelectorAll(".host-qr__eye")).toHaveLength(3);
  });

  it("puts the brandmark in the logo's square, inset by a module", () => {
    const logo = renderCode().querySelector(".host-qr__logo");
    expect(logo).toHaveAttribute("x", "15");
    expect(logo).toHaveAttribute("y", "15");
    expect(logo).toHaveAttribute("width", "3");
  });

  it("reveals the modules along a spiral, in order out from the middle", () => {
    const dot = renderCode().querySelector<SVGElement>(".host-qr__dot");
    // The far corner is last, or nearly.
    expect(parseFloat(dot?.style.animationDelay ?? "")).toBeGreaterThan(700);
  });

  it("feathers the ground with its own blur", () => {
    const qr = renderCode();
    const ref = qr.querySelector(".host-qr__ground")?.getAttribute("filter");
    const id = ref?.match(/^url\(#(.+)\)$/)?.[1];
    expect(id && qr.querySelector(`filter[id="${id}"]`)).toBeTruthy();
  });

  it("keeps the code the same size, whatever the glow adds", () => {
    const qr = renderCode();
    // 15rem for the code and its quiet zone: 25 of the 33 modules.
    expect(qr.style.getPropertyValue("--host-qr-scale")).toBe(String(33 / 25));
  });
});
