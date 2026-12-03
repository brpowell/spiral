import {
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type CSSProperties,
} from "react";
import "@/vendor/spiral-motion/bundle.js";
import type { QrMatrix } from "@/types/libraryHost";
import { IconBrandmark } from "@/components/icons";
import "./HostQrCode.css";

/**
 * The light margin a scanner needs to find the code's edge, in modules. The
 * spec asks for 4; phone scanners read 2 reliably, and the code is alone on
 * screen. The Rust test that decodes the code uses the same margin.
 */
const QUIET = 2;
/** A finder pattern's side, in modules. */
const FINDER = 7;
/** How long the spiral reveal takes to reach the last module. */
const REVEAL_MS = 900;
/** How long a module takes to grow in (`host-qr-dot` in the CSS). */
const DOT_MS = 420;
/**
 * The brandmark turns while the code draws in, as if it sends it out: the
 * motion's loader, two beats (a full turn, back to the mark's own pose), sped
 * up to end as the last module lands.
 */
const EMIT_BEATS = 2;
const EMIT_MS = REVEAL_MS + DOT_MS;
/** The loader's beat, in ms (its `loaderBeat`). */
const LOADER_BEAT_MS = 1100;
/**
 * The loader draws the glyph in a 780-unit square; the brandmark icon fits the
 * glyph's 681.5-unit height to its box. This keeps the two the same size.
 */
const LOADER_SQUARE = 780 / 681.5;

/** The card under the code reaches this far past the quiet zone, in modules. */
const CARD_PAD = 0.5;
/** The card's corner radius, in modules. */
const CARD_RADIUS = 2.4;
/**
 * How much of the card's edge shows below its face, in modules: its
 * thickness. A shadow alone vanishes on a dark dialog; the edge doesn't.
 */
const CARD_EDGE = 0.7;
/** Room around the card for its edge and shadow, so the canvas never cuts them. */
const MARGIN = 2.5;

/**
 * A code the library host shows for a device to scan: dots in a gradient of
 * the accent on a raised light card, with the brandmark in the middle. The
 * dots grow in along a spiral out from the brandmark while it turns, as if it
 * sends the code out. The modules under the brandmark are left out; the code's
 * error correction rebuilds them.
 */
export function HostQrCode({
  matrix,
  label,
}: {
  matrix: QrMatrix;
  label: string;
}) {
  const ids = useId().replace(/:/g, "");
  const { size, modules, logo } = matrix;
  const offset = QUIET + CARD_PAD + MARGIN;
  const span = size + offset * 2;
  const finders = [
    [0, 0],
    [size - FINDER, 0],
    [0, size - FINDER],
  ];
  const inFinder = (x: number, y: number) =>
    finders.some(
      ([fx, fy]) => x >= fx && x < fx + FINDER && y >= fy && y < fy + FINDER,
    );
  const underLogo = (x: number, y: number) =>
    x >= logo.x &&
    x < logo.x + logo.size &&
    y >= logo.y &&
    y < logo.y + logo.size;

  const dots: { x: number; y: number; delay: number }[] = [];
  const centre = size / 2;
  const maxRadius = Math.hypot(centre, centre);
  modules.forEach((dark, i) => {
    const x = i % size;
    const y = Math.floor(i / size);
    if (!dark || inFinder(x, y) || underLogo(x, y)) return;
    // Out from the middle, a turn per ring: an Archimedean spiral.
    const dx = x + 0.5 - centre;
    const dy = y + 0.5 - centre;
    const turn = (Math.atan2(dy, dx) + Math.PI) / (2 * Math.PI);
    const along = Math.hypot(dx, dy) / maxRadius;
    const delay = Math.min(1, along * 0.85 + turn * 0.15) * REVEAL_MS;
    dots.push({ x: x + offset, y: y + offset, delay });
  });

  const pad = 1;
  const markSide = logo.size - pad * 2;
  const markCentre = logo.x + offset + logo.size / 2;
  const markCentreY = logo.y + offset + logo.size / 2;
  const turning = useEmittingMark(markCentre, markCentreY, markSide);
  const cardSide = size + (QUIET + CARD_PAD) * 2;
  // The card adds room past the quiet zone; widen so the code keeps its size.
  const scale = span / (size + QUIET * 2);
  return (
    <svg
      className="host-qr"
      viewBox={`0 0 ${span} ${span}`}
      role="img"
      aria-label={label}
      style={{ "--host-qr-scale": scale } as CSSProperties}
    >
      <defs>
        <linearGradient
          id={`${ids}-ink`}
          gradientUnits="userSpaceOnUse"
          x1={offset}
          y1={offset}
          x2={offset + size}
          y2={offset + size}
        >
          <stop offset="0" className="host-qr__ink-from" />
          <stop offset="1" className="host-qr__ink-to" />
        </linearGradient>
        <linearGradient id={`${ids}-card`} x1="0" y1="0" x2="0" y2="1">
          <stop offset="0" className="host-qr__card-top" />
          <stop offset="1" className="host-qr__card-bottom" />
        </linearGradient>
        <filter id={`${ids}-lift`} x="-20%" y="-20%" width="140%" height="140%">
          <feDropShadow
            className="host-qr__lift"
            dx={0}
            dy={0.5}
            stdDeviation={0.6}
          />
        </filter>
      </defs>
      {/* The card's edge, showing below its face: its thickness. */}
      <rect
        className="host-qr__edge"
        x={MARGIN}
        y={MARGIN + CARD_EDGE}
        width={cardSide}
        height={cardSide}
        rx={CARD_RADIUS}
        filter={`url(#${ids}-lift)`}
      />
      <rect
        className="host-qr__card"
        x={MARGIN}
        y={MARGIN}
        width={cardSide}
        height={cardSide}
        rx={CARD_RADIUS}
        fill={`url(#${ids}-card)`}
      />
      <g className="host-qr__modules" fill={`url(#${ids}-ink)`}>
        {dots.map(({ x, y, delay }) => (
          <circle
            key={`${x},${y}`}
            className="host-qr__dot"
            cx={x + 0.5}
            cy={y + 0.5}
            r={0.45}
            style={{ animationDelay: `${delay}ms` } as CSSProperties}
          />
        ))}
      </g>
      {finders.map(([fx, fy]) => (
        <g key={`${fx},${fy}`} className="host-qr__eye">
          <rect
            x={fx + offset + 0.5}
            y={fy + offset + 0.5}
            width={FINDER - 1}
            height={FINDER - 1}
            rx={1.6}
            fill="none"
            strokeWidth={1}
          />
          <rect
            x={fx + offset + 2}
            y={fy + offset + 2}
            width={3}
            height={3}
            rx={0.9}
          />
        </g>
      ))}
      {/* The turning brandmark mounts here; the still one stands in without it. */}
      <g ref={turning.host} className="host-qr__logo" aria-hidden>
        {turning.mounted ? null : (
          <IconBrandmark
            x={logo.x + offset + pad}
            y={logo.y + offset + pad}
            width={markSide}
            height={markSide}
          />
        )}
      </g>
    </svg>
  );
}

/**
 * Mounts the motion bundle's loader in `host`, centred at (`cx`, `cy`) at the
 * brandmark's size, plays it for the reveal and stops it on the mark's own
 * pose. With reduced motion it holds still. `mounted` is false without the
 * bundle, and the still brandmark shows instead.
 */
function useEmittingMark(cx: number, cy: number, side: number) {
  const host = useRef<SVGGElement>(null);
  const [mounted, setMounted] = useState(false);
  useLayoutEffect(() => {
    const el = host.current;
    const loader = window.Spiral?.LogoLoader;
    if (!el || !loader) return;
    const controller = loader.mount(el, {
      speed: (EMIT_BEATS * LOADER_BEAT_MS) / EMIT_MS,
      label: "",
    });
    const mark = controller.element;
    mark.removeAttribute("role");
    mark.removeAttribute("aria-label");
    mark.setAttribute("class", "host-qr__mark");
    const box = side * LOADER_SQUARE;
    mark.style.cssText = "overflow: visible";
    mark.setAttribute("x", String(cx - box / 2));
    mark.setAttribute("y", String(cy - box / 2));
    mark.setAttribute("width", String(box));
    mark.setAttribute("height", String(box));
    setMounted(true);
    const settle = window.setTimeout(() => {
      controller.seek(EMIT_BEATS);
      controller.pause();
    }, EMIT_MS);
    return () => {
      window.clearTimeout(settle);
      controller.destroy();
      setMounted(false);
    };
  }, [cx, cy, side]);
  return { host, mounted };
}
