import { afterEach, describe, expect, it, vi } from "vitest";
import {
  DESIGN_COVER_SIZE,
  designCoverForSave,
  designCoverSvg,
  renderDesignCover,
} from "./designCoverImage";
import { DEFAULT_PLAYLIST_COVER_COLOR } from "./playlistCoverPresets";

function parse(svg: string): Document {
  return new DOMParser().parseFromString(svg, "image/svg+xml");
}

describe("designCoverSvg", () => {
  it("fills a solid design with its colour", () => {
    const doc = parse(
      designCoverSvg({
        coverBackground: "#ff0000",
        coverBackgroundEnd: null,
        coverIcon: "note",
      }),
    );
    const root = doc.documentElement;
    expect(root.getAttribute("width")).toBe(String(DESIGN_COVER_SIZE));
    expect(root.getAttribute("height")).toBe(String(DESIGN_COVER_SIZE));
    expect(doc.querySelector("rect")?.getAttribute("fill")).toBe("#ff0000");
    expect(doc.querySelector("linearGradient")).toBeNull();
  });

  it("runs a gradient corner to corner, as CSS 135deg does on a square", () => {
    const doc = parse(
      designCoverSvg({
        coverBackground: "#ff0000",
        coverBackgroundEnd: "#0000ff",
        coverIcon: "note",
      }),
    );
    const gradient = doc.querySelector("linearGradient")!;
    expect(
      ["x1", "y1", "x2", "y2"].map((a) => gradient.getAttribute(a)),
    ).toEqual(["0", "0", "1", "1"]);
    const stops = [...gradient.querySelectorAll("stop")].map((s) =>
      s.getAttribute("stop-color"),
    );
    expect(stops).toEqual(["#ff0000", "#0000ff"]);
    expect(doc.querySelector("rect")?.getAttribute("fill")).toBe("url(#bg)");
  });

  it("centres the white icon at 42% with the scaled drop shadow", () => {
    const doc = parse(
      designCoverSvg(
        {
          coverBackground: "#123456",
          coverBackgroundEnd: null,
          coverIcon: "note",
        },
        220,
      ),
    );
    const icon = doc.querySelector("g > svg")!;
    expect(Number(icon.getAttribute("width"))).toBeCloseTo(92.4);
    expect(Number(icon.getAttribute("height"))).toBeCloseTo(92.4);
    expect(Number(icon.getAttribute("x"))).toBeCloseTo(63.8);
    expect(icon.getAttribute("color")).toBe("#fff");
    expect(icon.getAttribute("viewBox")).toBeTruthy();
    expect(icon.children.length).toBeGreaterThan(0);
    // At the detail view's 220 px: drop-shadow(0 1px 2px rgb(0 0 0 / 0.35)).
    const shadow = doc.querySelector("feDropShadow")!;
    expect(Number(shadow.getAttribute("dy"))).toBeCloseTo(1);
    expect(Number(shadow.getAttribute("stdDeviation"))).toBeCloseTo(1);
    expect(shadow.getAttribute("flood-opacity")).toBe("0.35");
  });

  it("draws the defaults for empty fields and an unknown icon", () => {
    const empty = designCoverSvg({
      coverBackground: "  ",
      coverBackgroundEnd: " ",
      coverIcon: null,
    });
    const doc = parse(empty);
    expect(doc.querySelector("rect")?.getAttribute("fill")).toBe(
      DEFAULT_PLAYLIST_COVER_COLOR,
    );
    expect(doc.querySelector("linearGradient")).toBeNull();
    const unknown = designCoverSvg({
      coverBackground: null,
      coverBackgroundEnd: null,
      coverIcon: "no-such-icon",
    });
    expect(unknown).toBe(empty);
  });

  it("is the same for the same design", () => {
    const fields = {
      coverBackground: "#ff0000",
      coverBackgroundEnd: "#00ff00",
      coverIcon: "headphones",
    };
    expect(designCoverSvg(fields)).toBe(designCoverSvg({ ...fields }));
  });
});

describe("designCoverForSave", () => {
  afterEach(() => vi.restoreAllMocks());

  it("renders nothing for generated or custom covers", async () => {
    const fields = {
      coverBackground: "#ff0000",
      coverBackgroundEnd: null,
      coverIcon: "note",
    };
    expect(await designCoverForSave("generated", fields)).toBeNull();
    expect(await designCoverForSave("custom", fields)).toBeNull();
  });

  it("renders the design as a JPEG", async () => {
    vi.spyOn(URL, "createObjectURL").mockReturnValue("blob:cover");
    vi.spyOn(URL, "revokeObjectURL").mockImplementation(() => {});
    vi.spyOn(HTMLImageElement.prototype, "decode").mockResolvedValue();
    const drawImage = vi.fn();
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({
      drawImage,
    } as unknown as CanvasRenderingContext2D);
    const toBlob = vi
      .spyOn(HTMLCanvasElement.prototype, "toBlob")
      .mockImplementation((done) =>
        done(new Blob(["jpeg"], { type: "image/jpeg" })),
      );

    const render = await renderDesignCover({
      coverBackground: "#ff0000",
      coverBackgroundEnd: null,
      coverIcon: "note",
    });
    expect(render).toEqual({ jpegBase64: btoa("jpeg") });
    expect(toBlob).toHaveBeenCalledWith(
      expect.any(Function),
      "image/jpeg",
      0.85,
    );
    expect(drawImage).toHaveBeenCalledWith(
      expect.any(HTMLImageElement),
      0,
      0,
      DESIGN_COVER_SIZE,
      DESIGN_COVER_SIZE,
    );
  });

  it("saves without an image when the render fails", async () => {
    vi.spyOn(console, "warn").mockImplementation(() => {});
    vi.spyOn(URL, "createObjectURL").mockImplementation(() => {
      throw new Error("no blob URLs");
    });
    expect(
      await designCoverForSave("design", {
        coverBackground: "#ff0000",
        coverBackgroundEnd: null,
        coverIcon: "note",
      }),
    ).toBeNull();
  });
});
