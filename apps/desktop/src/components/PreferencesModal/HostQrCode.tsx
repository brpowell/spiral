import { useId, type CSSProperties } from "react";
import type { QrMatrix } from "@/types/libraryHost";
import { IconBrandmarkTwoTone } from "@/components/icons";
import "./HostQrCode.css";

/**
 * The light margin a scanner needs to find the code's edge, in modules. The
 * spec asks for 4; phone scanners read 2 reliably, and the code is alone on
 * screen. The Rust test that decodes the code uses the same margin.
 */
const QUIET = 2;
/** A finder pattern's side, in modules. */
const FINDER = 7;
/**
 * The brandmark starts turning first; once it has picked up speed the dots
 * start to spiral out of it, so it looks like the turn sends the code out.
 */
const LEAD_MS = 350;
/** How long the spiral reveal then takes to reach the last module. */
const REVEAL_MS = 800;
/** How long a band of modules takes to fade in (`host-qr-band` in the CSS). */
const DOT_MS = 360;
/**
 * The reveal moves out in this many bands, each one shape that fades in as a
 * whole. A code has some 2,000 modules: animated one by one, they cost a
 * repaint each, every frame, and the reveal stutters. In bands it looks the
 * same and stays smooth.
 */
const BANDS = 48;
/** A module's radius. */
const DOT_RADIUS = 0.45;
/**
 * The brandmark's one turn lands as the last module does. The CSS eases it
 * (`host-qr-turn`).
 */
const TURN_MS = LEAD_MS + REVEAL_MS + DOT_MS;

/**
 * The size the card takes while it waits for a code: a typical invite's. A
 * code of another size changes the card's width by under 1%.
 */
const WAITING_SIZE = 69;
/** The brandmark's share of the code's side (`LOGO_SIDE` in `add_device.rs`). */
const LOGO_SIDE = 0.24;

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
 * dots fade in along a spiral out from the brandmark while it turns, as if it
 * sends the code out. The modules under the brandmark are left out; the code's
 * error correction rebuilds them.
 *
 * Without a matrix it shows the card with the brandmark at rest and no code,
 * while one is being made, so the code can draw in where it will be.
 */
export function HostQrCode({
  matrix,
  label,
}: {
  matrix: QrMatrix | null;
  label: string;
}) {
  const ids = useId().replace(/:/g, "");
  const waiting = matrix == null;
  const { size, modules, logo } = matrix ?? {
    size: WAITING_SIZE,
    modules: [],
    logo: logoRegion(WAITING_SIZE),
  };
  const offset = QUIET + CARD_PAD + MARGIN;
  const span = size + offset * 2;
  const finders = waiting
    ? []
    : [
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

  const centre = size / 2;
  const maxRadius = Math.hypot(centre, centre);
  /** How far along the reveal the spiral reaches a point, from 0 to 1. */
  const reached = (px: number, py: number) => {
    // Out from the middle, a turn per ring: an Archimedean spiral.
    const dx = px - centre;
    const dy = py - centre;
    const turn = (Math.atan2(dy, dx) + Math.PI) / (2 * Math.PI);
    const along = Math.hypot(dx, dy) / maxRadius;
    return Math.min(1, along * 0.85 + turn * 0.15);
  };
  // Each band is one path of circles: its modules' spiral delays, rounded to
  // the band's.
  const bands: string[][] = Array.from({ length: BANDS }, () => []);
  modules.forEach((dark, i) => {
    const x = i % size;
    const y = Math.floor(i / size);
    if (!dark || inFinder(x, y) || underLogo(x, y)) return;
    const progress = reached(x + 0.5, y + 0.5);
    const left = round(x + offset + 0.5 - DOT_RADIUS);
    const cy = round(y + offset + 0.5);
    bands[Math.round(progress * (BANDS - 1))].push(
      `M${left} ${cy}a${DOT_RADIUS} ${DOT_RADIUS} 0 1 0 ${DOT_RADIUS * 2} 0` +
        `a${DOT_RADIUS} ${DOT_RADIUS} 0 1 0 ${-DOT_RADIUS * 2} 0`,
    );
  });

  const pad = 1;
  const markCentre = {
    x: logo.x + offset + logo.size / 2,
    y: logo.y + offset + logo.size / 2,
  };
  const cardSide = size + (QUIET + CARD_PAD) * 2;
  // The card adds room past the quiet zone; widen so the code keeps its size.
  const scale = span / (size + QUIET * 2);
  return (
    <svg
      className={waiting ? "host-qr host-qr--waiting" : "host-qr"}
      viewBox={`0 0 ${span} ${span}`}
      {...(waiting
        ? { "aria-hidden": true }
        : { role: "img", "aria-label": label })}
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
        {bands.map((dots, band) =>
          dots.length > 0 ? (
            <path
              key={band}
              className="host-qr__band"
              d={dots.join("")}
              style={{
                animationDelay: `${LEAD_MS + (band / (BANDS - 1)) * REVEAL_MS}ms`,
              }}
            />
          ) : null,
        )}
      </g>
      {finders.map(([fx, fy]) => (
        <g
          key={`${fx},${fy}`}
          className="host-qr__eye"
          // Each corner fades in as the spiral reaches its middle.
          style={{
            animationDelay: `${LEAD_MS + reached(fx + FINDER / 2, fy + FINDER / 2) * REVEAL_MS}ms`,
          }}
        >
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
      <g
        className="host-qr__logo"
        style={
          {
            transformOrigin: `${markCentre.x}px ${markCentre.y}px`,
            animationDuration: `${TURN_MS}ms`,
          } as CSSProperties
        }
      >
        <IconBrandmarkTwoTone
          aria-hidden
          x={logo.x + offset + pad}
          y={logo.y + offset + pad}
          width={logo.size - pad * 2}
          height={logo.size - pad * 2}
        />
      </g>
    </svg>
  );
}

/** Two decimals: enough for a module, and short paths. */
function round(value: number) {
  return Math.round(value * 100) / 100;
}

/** The square the brandmark covers, as `add_device.rs` places it. */
function logoRegion(size: number) {
  let side = Math.floor(size * LOGO_SIDE);
  if (side % 2 !== size % 2) side -= 1;
  const x = (size - side) / 2;
  return { x, y: x, size: side };
}
