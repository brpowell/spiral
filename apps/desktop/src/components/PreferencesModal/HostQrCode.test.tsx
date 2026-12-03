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

describe("HostQrCode", () => {
  beforeEach(() => {
    window.localStorage.setItem("spiral.dev.hostQrStyle", "squares");
  });

  it("draws the data modules, leaving out the finders and the logo's square", () => {
    const qr = renderCode();
    // Quiet zone of 4 on each side.
    expect(qr.getAttribute("viewBox")).toBe("0 0 29 29");
    expect(qr.querySelector(".host-qr__modules")?.getAttribute("d")).toBe(
      "M24 24h1v1h-1z",
    );
    expect(qr.querySelectorAll(".host-qr__eye")).toHaveLength(3);
  });

  it("puts the brandmark in the logo's square, inset by a module", () => {
    const logo = renderCode().querySelector(".host-qr__logo");
    expect(logo).toHaveAttribute("x", "13");
    expect(logo).toHaveAttribute("y", "13");
    expect(logo).toHaveAttribute("width", "3");
  });

  it("cycles through its styles in development builds, and remembers", () => {
    const qr = renderCode();
    expect(qr).toHaveClass("host-qr--squares");
    fireEvent.click(screen.getByRole("button", { name: /QR style/ }));
    const dots = screen.getByRole("img", { name: "Connection code" });
    expect(dots).toHaveClass("host-qr--dots");
    expect(dots.querySelector(".host-qr__modules")?.getAttribute("d")).toMatch(
      /^M24\.05 24\.5a/,
    );
    expect(window.localStorage.getItem("spiral.dev.hostQrStyle")).toBe("dots");
  });
});
