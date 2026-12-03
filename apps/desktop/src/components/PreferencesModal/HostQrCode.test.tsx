import { fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it } from "vitest";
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

const STYLE_KEY = "spiral.dev.hostQrStyle";

describe("HostQrCode", () => {
  beforeEach(() => {
    window.localStorage.setItem(STYLE_KEY, "brand");
  });

  it("draws the data modules, leaving out the finders and the logo's square", () => {
    const qr = renderCode();
    // Quiet zone of 4 on each side.
    expect(qr.getAttribute("viewBox")).toBe("0 0 29 29");
    // Only the far corner's module, as a dot.
    expect(qr.querySelector(".host-qr__modules")?.getAttribute("d")).toBe(
      "M24.05 24.5a0.45 0.45 0 1 0 0.9 0a0.45 0.45 0 1 0 -0.9 0z",
    );
    expect(qr.querySelectorAll(".host-qr__eye")).toHaveLength(3);
  });

  it("puts the brandmark in the logo's square, inset by a module", () => {
    const logo = renderCode().querySelector(".host-qr__logo");
    expect(logo).toHaveAttribute("x", "13");
    expect(logo).toHaveAttribute("y", "13");
    expect(logo).toHaveAttribute("width", "3");
  });

  it("feathers a halo past the quiet zone without moving the code", () => {
    window.localStorage.setItem(STYLE_KEY, "halo");
    const qr = renderCode();
    expect(qr).toHaveClass("host-qr--halo");
    // Six more modules a side for the feather.
    expect(qr.getAttribute("viewBox")).toBe("0 0 41 41");
    expect(qr.querySelector(".host-qr__logo")).toHaveAttribute("x", "19");
  });

  it("reveals the modules one by one, out from the middle", () => {
    window.localStorage.setItem(STYLE_KEY, "spiral");
    const dots = renderCode().querySelectorAll(".host-qr__dot");
    expect(dots).toHaveLength(1);
    expect(dots[0]).toHaveAttribute("cx", "30.5");
    expect((dots[0] as SVGElement).style.animationDelay).toMatch(/ms$/);
  });

  it("cycles through its styles in development builds, and remembers", () => {
    expect(renderCode()).toHaveClass("host-qr--card");
    fireEvent.click(screen.getByRole("button", { name: /QR style/ }));
    expect(screen.getByRole("img", { name: "Connection code" })).toHaveClass(
      "host-qr--halo",
    );
    expect(window.localStorage.getItem(STYLE_KEY)).toBe("halo");
  });
});
