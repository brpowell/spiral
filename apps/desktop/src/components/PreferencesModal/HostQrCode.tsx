import { useId, useState, type CSSProperties } from "react";
import type { QrMatrix } from "@/types/libraryHost";
import { IconBrandmark } from "@/components/icons";
import "./HostQrCode.css";

/** The quiet zone a scanner needs around the code, in modules. */
const QUIET = 4;
/** A finder pattern's side, in modules. */
const FINDER = 7;
/** How far a halo feathers out past the quiet zone, in modules. */
const FEATHER = 6;
/** How long the spiral reveal takes to reach the last module. */
const REVEAL_MS = 900;

/**
 * TEMPORARY: the styles being compared. Development builds can cycle
 * through them under the code; once one is chosen, the others go.
 */
interface QrLook {
  name: string;
  /** What the code sits on: a light card, a light pool that feathers into
   * the dialog, or the dialog itself. */
  ground: "card" | "halo" | "surface";
  /** Modules in one ink, or a gradient across the code. */
  gradient: boolean;
  /** The modules appear along a spiral from the brandmark. */
  reveal: boolean;
}
const QR_LOOKS = {
  brand: { name: "Brand dots", ground: "card", gradient: false, reveal: false },
  halo: { name: "Halo", ground: "halo", gradient: false, reveal: false },
  spiral: {
    name: "Halo, gradient, spiral reveal",
    ground: "halo",
    gradient: true,
    reveal: true,
  },
  surface: {
    name: "On the dialog (experimental)",
    ground: "surface",
    gradient: false,
    reveal: false,
  },
} satisfies Record<string, QrLook>;
type QrStyle = keyof typeof QR_LOOKS;
const QR_STYLES = Object.keys(QR_LOOKS) as QrStyle[];
const QR_STYLE_KEY = "spiral.dev.hostQrStyle";

function savedStyle(): QrStyle {
  const saved = window.localStorage.getItem(QR_STYLE_KEY);
  return QR_STYLES.find((style) => style === saved) ?? "halo";
}

/**
 * A code the library host shows for a device to scan, with the brandmark
 * in its middle. Dark modules on a light ground with the quiet zone. The
 * modules under the brandmark are left out; the code's error correction
 * rebuilds them.
 */
export function HostQrCode({
  matrix,
  label,
}: {
  matrix: QrMatrix;
  label: string;
}) {
  const [style, setStyle] = useState<QrStyle>(savedStyle);
  const cycle = () => {
    const next = QR_STYLES[(QR_STYLES.indexOf(style) + 1) % QR_STYLES.length];
    window.localStorage.setItem(QR_STYLE_KEY, next);
    setStyle(next);
  };
  return (
    <>
      {/* Keyed by style, so switching replays the reveal. */}
      <QrSvg key={style} matrix={matrix} label={label} style={style} />
      {import.meta.env.DEV ? (
        <button type="button" className="host-qr__dev-style" onClick={cycle}>
          QR style: {QR_LOOKS[style].name} ({QR_STYLES.indexOf(style) + 1}/
          {QR_STYLES.length})
        </button>
      ) : null}
    </>
  );
}

function QrSvg({
  matrix,
  label,
  style,
}: {
  matrix: QrMatrix;
  label: string;
  style: QrStyle;
}) {
  const look: QrLook = QR_LOOKS[style];
  const ids = useId().replace(/:/g, "");
  const { size, modules, logo } = matrix;
  // A halo needs room to feather out past the quiet zone.
  const margin = look.ground === "halo" ? FEATHER : 0;
  const offset = QUIET + margin;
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
  // One path draws fastest; the reveal needs a node per module.
  const path = look.reveal
    ? ""
    : dots
        .map(
          ({ x, y }) =>
            `M${x + 0.05} ${y + 0.5}a0.45 0.45 0 1 0 0.9 0a0.45 0.45 0 1 0 -0.9 0z`,
        )
        .join("");

  const ink = look.gradient ? `url(#${ids}-ink)` : undefined;
  const pad = 1;
  return (
    <svg
      className={`host-qr host-qr--${look.ground}`}
      viewBox={`0 0 ${span} ${span}`}
      role="img"
      aria-label={label}
      shapeRendering="geometricPrecision"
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
          <feGaussianBlur stdDeviation={FEATHER / 3} />
        </filter>
      </defs>
      {look.ground === "card" ? (
        <rect className="host-qr__ground" width={span} height={span} />
      ) : null}
      {look.ground === "halo" ? (
        // Solid under the code and the quiet zone, plus a module, so the
        // blur only softens what lies beyond.
        <rect
          className="host-qr__ground"
          x={margin - 2}
          y={margin - 2}
          width={size + QUIET * 2 + 4}
          height={size + QUIET * 2 + 4}
          rx={4}
          filter={`url(#${ids}-feather)`}
        />
      ) : null}
      {look.reveal ? (
        <g className="host-qr__modules" fill={ink}>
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
      ) : (
        <path className="host-qr__modules" d={path} fill={ink} />
      )}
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
