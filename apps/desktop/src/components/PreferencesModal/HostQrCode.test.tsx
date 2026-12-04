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
    expect(qr.getAttribute("viewBox")).toBe("0 0 31 31");
    // Only the far corner's module, past the 2-module quiet zone, the card's half and the margin's 2.5.
    const bands = qr.querySelectorAll(".host-qr__band");
    expect(bands).toHaveLength(1);
    // A circle of radius 0.45 about 25.5, 25.5.
    expect(bands[0]).toHaveAttribute(
      "d",
      "M25.05 25.5a0.45 0.45 0 1 0 0.9 0a0.45 0.45 0 1 0 -0.9 0",
    );
    expect(qr.querySelectorAll(".host-qr__eye")).toHaveLength(3);
  });

  it("puts the brandmark in the logo's square, inset by a module", () => {
    const logo = renderCode().querySelector(".host-qr__logo svg");
    expect(logo).toHaveAttribute("x", "14");
    expect(logo).toHaveAttribute("y", "14");
    expect(logo).toHaveAttribute("width", "3");
  });

  it("draws the brandmark in two tones, the heads clipped to the notes", () => {
    const qr = renderCode();
    const paths = qr.querySelectorAll(".host-qr__logo g > path");
    expect(paths).toHaveLength(2);
    const id = paths[1]
      ?.getAttribute("clip-path")
      ?.match(/^url\(#(.+)\)$/)?.[1];
    expect(id && qr.querySelector(`clipPath[id="${id}"] path`)).toBeTruthy();
  });

  it("turns the brandmark about its middle, over the whole reveal", () => {
    const logo = renderCode().querySelector<SVGGElement>(".host-qr__logo");
    // The logo's square is 14 to 17 past the margin: its middle is 15.5.
    expect(logo?.style.transformOrigin).toBe("15.5px 15.5px");
    // The dots start after 350 ms, the last by 1150 and it grows in for 360.
    expect(logo?.style.animationDuration).toBe("1510ms");
  });

  it("waits for its code as the card and the brandmark, at rest", () => {
    const { container } = render(<HostQrCode matrix={null} label="" />);
    const card = container.querySelector("svg.host-qr");
    expect(card).toHaveClass("host-qr--waiting");
    expect(card).toHaveAttribute("aria-hidden", "true");
    expect(card).not.toHaveAttribute("role");
    expect(card?.querySelector(".host-qr__card")).toBeTruthy();
    expect(card?.querySelector(".host-qr__logo svg")).toBeTruthy();
    expect(
      card?.querySelectorAll(".host-qr__band, .host-qr__eye"),
    ).toHaveLength(0);
    // A typical code's size, so the card hardly moves when the code comes.
    expect(card?.getAttribute("viewBox")).toBe("0 0 79 79");
  });

  it("reveals the modules along a spiral, in order out from the middle", () => {
    const band = renderCode().querySelector<SVGElement>(".host-qr__band");
    // The far corner is last, or nearly.
    expect(parseFloat(band?.style.animationDelay ?? "")).toBeGreaterThan(1000);
  });

  it("draws a full code in at most 48 bands, so it reveals smoothly", () => {
    const full: QrMatrix = {
      size: 21,
      modules: Array.from({ length: 21 * 21 }, () => true),
      logo: { x: 8, y: 8, size: 5 },
    };
    const { container } = render(
      <HostQrCode matrix={full} label="Full code" />,
    );
    const bands = container.querySelectorAll(".host-qr__band");
    expect(bands.length).toBeGreaterThan(1);
    expect(bands.length).toBeLessThanOrEqual(48);
    expect(container.querySelector("circle")).toBeNull();
  });

  it("fades the corners' eyes in when the spiral reaches them", () => {
    const eyes = [
      ...renderCode().querySelectorAll<SVGGElement>(".host-qr__eye"),
    ];
    const delays = eyes.map((eye) => parseFloat(eye.style.animationDelay));
    // Not at once with the code: after the brandmark's lead, within the reveal.
    for (const delay of delays) {
      expect(delay).toBeGreaterThan(350);
      expect(delay).toBeLessThanOrEqual(1150);
    }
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
