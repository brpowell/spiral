import { useId, useState, type CSSProperties } from "react";
import type { QrMatrix } from "@/types/libraryHost";
import { IconBrandmark } from "@/components/icons";
import "./HostQrCode.css";

/** The quiet zone a scanner needs around the code, in modules. */
const QUIET = 4;
/** A finder pattern's side, in modules. */
const FINDER = 7;
/** How long the spiral reveal takes to reach the last module. */
const REVEAL_MS = 900;

/**
 * TEMPORARY: how far the light ground glows into the dialog. Development
 * builds can cycle through these under the code; once one is chosen, the
 * others go.
 */
const GLOWS = {
  original: { name: "Original", feather: 6 },
  softer: { name: "Softer", feather: 4 },
  subtle: { name: "Subtle", feather: 2 },
} as const;
type Glow = keyof typeof GLOWS;
const GLOW_NAMES = Object.keys(GLOWS) as Glow[];
const GLOW_KEY = "spiral.dev.hostQrGlow";

function savedGlow(): Glow {
  const saved = window.localStorage.getItem(GLOW_KEY);
  return GLOW_NAMES.find((glow) => glow === saved) ?? "softer";
}

/**
 * A code the library host shows for a device to scan: dots in a gradient of
 * the accent on a light ground that feathers into the dialog, with the
 * brandmark in the middle. The dots grow in along a spiral out from the
 * brandmark. The modules under the brandmark are left out; the code's error
 * correction rebuilds them.
 */
export function HostQrCode({
  matrix,
  label,
}: {
  matrix: QrMatrix;
  label: string;
}) {
  const [glow, setGlow] = useState<Glow>(savedGlow);
  const cycle = () => {
    const next = GLOW_NAMES[(GLOW_NAMES.indexOf(glow) + 1) % GLOW_NAMES.length];
    window.localStorage.setItem(GLOW_KEY, next);
    setGlow(next);
  };
  return (
    <>
      {/* Keyed by glow, so switching replays the reveal. */}
      <QrSvg key={glow} matrix={matrix} label={label} glow={glow} />
      {import.meta.env.DEV ? (
        <button type="button" className="host-qr__dev-style" onClick={cycle}>
          QR glow: {GLOWS[glow].name} ({GLOW_NAMES.indexOf(glow) + 1}/
          {GLOW_NAMES.length})
        </button>
      ) : null}
    </>
  );
}

function QrSvg({
  matrix,
  label,
  glow,
}: {
  matrix: QrMatrix;
  label: string;
  glow: Glow;
}) {
  const ids = useId().replace(/:/g, "");
  const { size, modules, logo } = matrix;
  const feather = GLOWS[glow].feather;
  const offset = QUIET + feather;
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
  // The glow adds room past the quiet zone; widen so the code keeps its size.
  const scale = span / (size + QUIET * 2);
  return (
    <svg
      className={`host-qr host-qr--${glow}`}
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
        <filter
          id={`${ids}-feather`}
          x="-50%"
          y="-50%"
          width="200%"
          height="200%"
        >
          <feGaussianBlur stdDeviation={feather / 3} />
        </filter>
      </defs>
      {/*
       * Solid under the code and the quiet zone, plus two modules, so the
       * blur only softens what lies beyond.
       */}
      <rect
        className="host-qr__ground"
        x={feather - 2}
        y={feather - 2}
        width={size + QUIET * 2 + 4}
        height={size + QUIET * 2 + 4}
        rx={4}
        filter={`url(#${ids}-feather)`}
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
      <IconBrandmark
        className="host-qr__logo"
        aria-hidden
        x={logo.x + offset + pad}
        y={logo.y + offset + pad}
        width={logo.size - pad * 2}
        height={logo.size - pad * 2}
      />
    </svg>
  );
}
