import { useState } from "react";
import type { QrMatrix } from "@/types/libraryHost";
import { IconBrandmark } from "@/components/icons";
import "./HostQrCode.css";

/** The quiet zone a scanner needs around the code, in modules. */
const QUIET = 4;
/** A finder pattern's side, in modules. */
const FINDER = 7;

/**
 * TEMPORARY: the styles being compared. Development builds can cycle
 * through them under the code; once one is chosen, the others go.
 */
const QR_STYLES = ["squares", "dots", "brand"] as const;
type QrStyle = (typeof QR_STYLES)[number];
const QR_STYLE_NAMES: Record<QrStyle, string> = {
  squares: "Squares",
  dots: "Dots",
  brand: "Brand dots",
};
const QR_STYLE_KEY = "spiral.dev.hostQrStyle";

function savedStyle(): QrStyle {
  const saved = window.localStorage.getItem(QR_STYLE_KEY);
  return QR_STYLES.find((style) => style === saved) ?? "dots";
}

/**
 * A code the library host shows for a device to scan, with the brandmark
 * in its middle: dark on light whatever the theme, with the quiet zone. The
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
      <QrSvg matrix={matrix} label={label} style={style} />
      {import.meta.env.DEV ? (
        <button type="button" className="host-qr__dev-style" onClick={cycle}>
          QR style: {QR_STYLE_NAMES[style]} ({QR_STYLES.indexOf(style) + 1}/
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
  const { size, modules, logo } = matrix;
  const span = size + QUIET * 2;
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

  const square = style === "squares";
  let path = "";
  modules.forEach((dark, i) => {
    const x = i % size;
    const y = Math.floor(i / size);
    if (!dark || inFinder(x, y) || underLogo(x, y)) return;
    const px = x + QUIET;
    const py = y + QUIET;
    path += square
      ? `M${px} ${py}h1v1h-1z`
      : // A dot of radius 0.45, as two arcs.
        `M${px + 0.05} ${py + 0.5}a0.45 0.45 0 1 0 0.9 0a0.45 0.45 0 1 0 -0.9 0z`;
  });

  const eyeRadius = square ? 0 : 1.6;
  const pupilRadius = square ? 0 : 0.9;
  // Every variant keeps the logo's padding at one module.
  const pad = 1;
  return (
    <svg
      className={`host-qr host-qr--${style}`}
      viewBox={`0 0 ${span} ${span}`}
      role="img"
      aria-label={label}
      shapeRendering={square ? "crispEdges" : "geometricPrecision"}
    >
      <rect width={span} height={span} fill="#fff" />
      <path className="host-qr__modules" d={path} />
      {finders.map(([fx, fy]) => (
        <g key={`${fx},${fy}`} className="host-qr__eye">
          <rect
            x={fx + QUIET + 0.5}
            y={fy + QUIET + 0.5}
            width={FINDER - 1}
            height={FINDER - 1}
            rx={eyeRadius}
            fill="none"
            strokeWidth={1}
          />
          <rect
            x={fx + QUIET + 2}
            y={fy + QUIET + 2}
            width={3}
            height={3}
            rx={pupilRadius}
          />
        </g>
      ))}
      <IconBrandmark
        className="host-qr__logo"
        aria-hidden
        x={logo.x + QUIET + pad}
        y={logo.y + QUIET + pad}
        width={logo.size - pad * 2}
        height={logo.size - pad * 2}
      />
    </svg>
  );
}
