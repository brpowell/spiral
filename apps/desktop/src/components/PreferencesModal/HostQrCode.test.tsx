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

const CARD_KEY = "spiral.dev.hostQrCard";

describe("HostQrCode", () => {
  beforeEach(() => {
    window.localStorage.setItem(CARD_KEY, "raised");
  });

  it("draws the data modules, leaving out the finders and the logo's square", () => {
    const qr = renderCode();
    expect(qr.getAttribute("viewBox")).toBe("0 0 31 31");
    // Only the far corner's module, past the 2-module quiet zone, the card's half and the margin's 2.5.
    const dots = qr.querySelectorAll(".host-qr__dot");
    expect(dots).toHaveLength(1);
    expect(dots[0]).toHaveAttribute("cx", "25.5");
    expect(qr.querySelectorAll(".host-qr__eye")).toHaveLength(3);
  });

  it("puts the brandmark in the logo's square, inset by a module", () => {
    const logo = renderCode().querySelector(".host-qr__logo");
    expect(logo).toHaveAttribute("x", "14");
    expect(logo).toHaveAttribute("y", "14");
    expect(logo).toHaveAttribute("width", "3");
  });

  it("reveals the modules along a spiral, in order out from the middle", () => {
    const dot = renderCode().querySelector<SVGElement>(".host-qr__dot");
    // The far corner is last, or nearly.
    expect(parseFloat(dot?.style.animationDelay ?? "")).toBeGreaterThan(700);
  });

  it("keeps the code the same size, whatever the glow adds", () => {
    const qr = renderCode();
    // 15rem for the code and its quiet zone: 25 of the 31 modules.
    expect(qr.style.getPropertyValue("--host-qr-scale")).toBe(String(31 / 25));
  });

  it("lifts the raised card with a drop shadow", () => {
    const qr = renderCode();
    const card = qr.querySelector(".host-qr__card");
    const id = card?.getAttribute("filter")?.match(/^url\(#(.+)\)$/)?.[1];
    expect(
      id && qr.querySelector(`filter[id="${id}"] feDropShadow`),
    ).toBeTruthy();
    expect(qr.querySelector(".host-qr__plate")).toBeNull();
  });

  it("cycles through card styles in development builds, and remembers", () => {
    expect(renderCode()).toHaveClass("host-qr--raised");
    fireEvent.click(screen.getByRole("button", { name: /QR card/ }));
    fireEvent.click(screen.getByRole("button", { name: /QR card/ }));
    const qr = screen.getByRole("img", { name: "Connection code" });
    expect(qr).toHaveClass("host-qr--plate");
    expect(qr.querySelector(".host-qr__plate")).toBeTruthy();
    expect(window.localStorage.getItem(CARD_KEY)).toBe("plate");
  });
});
