import { useId, type CSSProperties } from "react";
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

/**
 * The glow: the light ground stays solid a module past the quiet zone, then
 * blurs out. Only looks; the quiet zone itself stays light.
 */
const GLOW_SOLID = 1;
const GLOW_BLUR = 0.9;
/**
 * Light themes add a soft accent shadow behind the ground, wider than the
 * glow, so its edge stands out from a light dialog.
 */
const SHADOW_BLUR = 1.5;
/** Room past the quiet zone for the widest blur, so the canvas edge never cuts it. */
const FEATHER = Math.ceil(GLOW_SOLID + SHADOW_BLUR * 3);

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
  const ids = useId().replace(/:/g, "");
  const { size, modules, logo } = matrix;
  const offset = QUIET + FEATHER;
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
        <filter
          id={`${ids}-feather`}
          x="-50%"
          y="-50%"
          width="200%"
          height="200%"
        >
          <feGaussianBlur stdDeviation={GLOW_BLUR} />
        </filter>
        <filter
          id={`${ids}-shadow`}
          x="-50%"
          y="-50%"
          width="200%"
          height="200%"
        >
          <feGaussianBlur stdDeviation={SHADOW_BLUR} />
        </filter>
      </defs>
      <rect
        className="host-qr__shadow"
        x={FEATHER - GLOW_SOLID}
        y={FEATHER - GLOW_SOLID}
        width={size + (QUIET + GLOW_SOLID) * 2}
        height={size + (QUIET + GLOW_SOLID) * 2}
        rx={2}
        filter={`url(#${ids}-shadow)`}
      />
      <rect
        className="host-qr__ground"
        x={FEATHER - GLOW_SOLID}
        y={FEATHER - GLOW_SOLID}
        width={size + (QUIET + GLOW_SOLID) * 2}
        height={size + (QUIET + GLOW_SOLID) * 2}
        rx={2}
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
