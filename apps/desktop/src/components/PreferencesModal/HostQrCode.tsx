import { useId, useState, type CSSProperties } from "react";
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

/** The card under the code reaches this far past the quiet zone, in modules. */
const CARD_PAD = 0.5;
/** The card's corner radius, in modules. */
const CARD_RADIUS = 2.4;
/** How far the offset plate peeks out below right, in modules. */
const PLATE_OFFSET = 1.4;
/** Room around the card for its shadow or plate, so the canvas never cuts them. */
const MARGIN = 2.5;

/**
 * TEMPORARY: the card styles being compared. Development builds can cycle
 * through them under the code; once one is chosen, the others go.
 */
const CARDS = {
  raised: "Raised",
  bezel: "Bezel",
  plate: "Offset plate",
} as const;
type Card = keyof typeof CARDS;
const CARD_NAMES = Object.keys(CARDS) as Card[];
const CARD_KEY = "spiral.dev.hostQrCard";

function savedCard(): Card {
  const saved = window.localStorage.getItem(CARD_KEY);
  return CARD_NAMES.find((card) => card === saved) ?? "raised";
}

/**
 * A code the library host shows for a device to scan: dots in a gradient of
 * the accent on a light card, with the brandmark in the middle. The dots grow in along a spiral out from the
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
  const [card, setCard] = useState<Card>(savedCard);
  const cycle = () => {
    const next = CARD_NAMES[(CARD_NAMES.indexOf(card) + 1) % CARD_NAMES.length];
    window.localStorage.setItem(CARD_KEY, next);
    setCard(next);
  };
  return (
    <>
      <QrSvg matrix={matrix} label={label} card={card} />
      {import.meta.env.DEV ? (
        <button type="button" className="host-qr__dev-style" onClick={cycle}>
          QR card: {CARDS[card]} ({CARD_NAMES.indexOf(card) + 1}/
          {CARD_NAMES.length})
        </button>
      ) : null}
    </>
  );
}

function QrSvg({
  matrix,
  label,
  card,
}: {
  matrix: QrMatrix;
  label: string;
  card: Card;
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
  const cardSide = size + (QUIET + CARD_PAD) * 2;
  // The card adds room past the quiet zone; widen so the code keeps its size.
  const scale = span / (size + QUIET * 2);
  return (
    <svg
      className={`host-qr host-qr--${card}`}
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
      {card === "plate" ? (
        <rect
          className="host-qr__plate"
          x={MARGIN + PLATE_OFFSET}
          y={MARGIN + PLATE_OFFSET}
          width={cardSide}
          height={cardSide}
          rx={CARD_RADIUS}
        />
      ) : null}
      <rect
        className="host-qr__card"
        x={MARGIN}
        y={MARGIN}
        width={cardSide}
        height={cardSide}
        rx={CARD_RADIUS}
        fill={card === "raised" ? `url(#${ids}-card)` : undefined}
        filter={card === "raised" ? `url(#${ids}-lift)` : undefined}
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
