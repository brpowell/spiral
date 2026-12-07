import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { SpiralIcon } from "@/lib/iconLibrary";
import type { DesignCoverRender } from "@/lib/tauri";
import { defaultPlaylistDesignCover } from "./playlistCoverPresets";

/**
 * A design-mode cover as an image, for sync clients that do not have the
 * desktop's icon library. Drawn as `PlaylistDesignedArt` draws it: the
 * background colour or a 135° gradient, and the white icon at 42% with its
 * drop shadow. The desktop itself keeps drawing designs live from the fields.
 */

/** Edge of the saved image, in pixels. */
export const DESIGN_COVER_SIZE = 600;

/**
 * Version of the drawing below. Bump it whenever a change would alter the
 * image (size, shadow, layout, icons): the startup backfill then renders
 * every design cover again.
 */
export const DESIGN_COVER_RENDER_VERSION = 1;

/**
 * The playlist detail view's cover (220 px) is the largest the desktop draws;
 * the image is that cover scaled up, so the shadow scales with it.
 */
const REFERENCE_EDGE = 220;
/** `.playlist-art__design-icon svg`: 42% of the cover. */
const ICON_FRACTION = 0.42;
/** `drop-shadow(0 1px 2px rgb(0 0 0 / 0.35))` at the reference edge. */
const SHADOW_OFFSET_Y = 1;
const SHADOW_BLUR = 2;
const SHADOW_OPACITY = 0.35;

const SVG_NS = "http://www.w3.org/2000/svg";

export type DesignCoverFields = {
  coverBackground: string | null;
  coverBackgroundEnd: string | null;
  coverIcon: string | null;
};

/** The library icon's `<svg>`, rendered by React, detached. */
function renderIconElement(iconId: string): SVGSVGElement | null {
  const container = document.createElement("div");
  const root = createRoot(container);
  flushSync(() => root.render(<SpiralIcon id={iconId} />));
  const svg = container.querySelector("svg");
  const copy = svg ? (svg.cloneNode(true) as SVGSVGElement) : null;
  root.unmount();
  return copy;
}

function svgElement<K extends keyof SVGElementTagNameMap>(
  name: K,
  attrs: Record<string, string | number>,
): SVGElementTagNameMap[K] {
  const el = document.createElementNS(SVG_NS, name);
  for (const [key, value] of Object.entries(attrs)) {
    el.setAttribute(key, String(value));
  }
  return el;
}

/** The cover as one standalone SVG document. */
export function designCoverSvg(
  fields: DesignCoverFields,
  size = DESIGN_COVER_SIZE,
): string {
  const defaults = defaultPlaylistDesignCover();
  const background = fields.coverBackground?.trim() || defaults.coverBackground;
  const end = fields.coverBackgroundEnd?.trim() || null;
  const scale = size / REFERENCE_EDGE;

  const svg = svgElement("svg", {
    xmlns: SVG_NS,
    width: size,
    height: size,
    viewBox: `0 0 ${size} ${size}`,
  });
  const defs = svgElement("defs", {});
  svg.append(defs);

  let fill = background;
  if (end) {
    // CSS 135deg on a square runs corner to corner, top-left to bottom-right.
    const gradient = svgElement("linearGradient", {
      id: "bg",
      x1: 0,
      y1: 0,
      x2: 1,
      y2: 1,
    });
    gradient.append(
      svgElement("stop", { offset: 0, "stop-color": background }),
      svgElement("stop", { offset: 1, "stop-color": end }),
    );
    defs.append(gradient);
    fill = "url(#bg)";
  }
  svg.append(svgElement("rect", { width: size, height: size, fill }));

  // CSS drop-shadow(x y r) is feDropShadow with stdDeviation r / 2.
  const filter = svgElement("filter", {
    id: "shadow",
    filterUnits: "userSpaceOnUse",
    x: 0,
    y: 0,
    width: size,
    height: size,
    "color-interpolation-filters": "sRGB",
  });
  filter.append(
    svgElement("feDropShadow", {
      dx: 0,
      dy: SHADOW_OFFSET_Y * scale,
      stdDeviation: (SHADOW_BLUR * scale) / 2,
      "flood-color": "#000",
      "flood-opacity": SHADOW_OPACITY,
    }),
  );
  defs.append(filter);

  const icon = renderIconElement(fields.coverIcon ?? defaults.coverIcon);
  if (icon) {
    const edge = size * ICON_FRACTION;
    const offset = (size - edge) / 2;
    icon.setAttribute("x", String(offset));
    icon.setAttribute("y", String(offset));
    icon.setAttribute("width", String(edge));
    icon.setAttribute("height", String(edge));
    icon.setAttribute("color", "#fff");
    icon.removeAttribute("class");
    icon.removeAttribute("aria-hidden");
    const group = svgElement("g", { filter: "url(#shadow)" });
    group.append(icon);
    svg.append(group);
  }

  return new XMLSerializer().serializeToString(svg);
}

function blobToBase64(blob: Blob): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      const url = String(reader.result);
      resolve(url.slice(url.indexOf(",") + 1));
    };
    reader.onerror = () => reject(reader.error);
    reader.readAsDataURL(blob);
  });
}

/** The cover as a square PNG, base64-encoded for the playlist commands. */
export async function renderDesignCover(
  fields: DesignCoverFields,
): Promise<DesignCoverRender> {
  return {
    pngBase64: await renderDesignCoverPng(fields),
    renderVersion: DESIGN_COVER_RENDER_VERSION,
  };
}

async function renderDesignCoverPng(
  fields: DesignCoverFields,
  size = DESIGN_COVER_SIZE,
): Promise<string> {
  const svg = designCoverSvg(fields, size);
  const url = URL.createObjectURL(new Blob([svg], { type: "image/svg+xml" }));
  try {
    const img = new Image(size, size);
    img.src = url;
    await img.decode();
    const canvas = document.createElement("canvas");
    canvas.width = size;
    canvas.height = size;
    const ctx = canvas.getContext("2d");
    if (!ctx) throw new Error("no 2D canvas for the design cover");
    ctx.drawImage(img, 0, 0, size, size);
    const png = await new Promise<Blob>((resolve, reject) =>
      canvas.toBlob(
        (blob) =>
          blob ? resolve(blob) : reject(new Error("design cover PNG failed")),
        "image/png",
      ),
    );
    return await blobToBase64(png);
  } finally {
    URL.revokeObjectURL(url);
  }
}

/**
 * The render to save with a playlist, or null when the cover is not a design
 * or the render failed (the playlist then has no cover image, and the startup
 * backfill tries again).
 */
export async function designCoverForSave(
  imageMode: string,
  fields: DesignCoverFields,
): Promise<DesignCoverRender | null> {
  if (imageMode !== "design") return null;
  try {
    return await renderDesignCover(fields);
  } catch (err) {
    console.warn("[playlists] design cover render failed", err);
    return null;
  }
}
