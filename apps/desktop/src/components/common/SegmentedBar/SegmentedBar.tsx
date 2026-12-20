import type { CSSProperties } from "react";
import "./SegmentedBar.css";

export interface BarSegment {
  /** Identifies the segment in its bar. */
  id: string;
  label: string;
  /** The segment's share of the bar's `total`. */
  value: number;
  /** The value as the key shows it, such as "6.2 GB". */
  valueLabel: string;
  /** Any CSS color. Leave it out for the part that is empty, such as free space. */
  color?: string;
}

export interface SegmentedBarProps {
  /** What the bar measures, for screen readers. */
  label: string;
  /** In order, from the start of the bar. */
  segments: readonly BarSegment[];
  /** The whole bar's value. Defaults to the sum of the segments. */
  total?: number;
  className?: string;
}

/**
 * One bar split into colored parts of a whole, with a key under it naming
 * each part and its value. Parts with no value are left out of both.
 */
export function SegmentedBar({
  label,
  segments,
  total,
  className,
}: SegmentedBarProps) {
  const sum = segments.reduce((acc, { value }) => acc + share(value), 0);
  // Segments past the total would overflow the bar, so it grows to fit them.
  const whole = Math.max(total ?? 0, sum);

  return (
    <div className={["segmented-bar", className].filter(Boolean).join(" ")}>
      <div className="segmented-bar__track" aria-hidden>
        {segments.map(({ id, label: name, value, valueLabel, color }) =>
          color != null && share(value) > 0 ? (
            <div
              key={id}
              className="segmented-bar__segment"
              title={`${name}: ${valueLabel}`}
              style={
                {
                  "--segment-color": color,
                  "--segment-size": `${(share(value) / whole) * 100}%`,
                } as CSSProperties
              }
            />
          ) : null,
        )}
      </div>
      <ul className="segmented-bar__key" aria-label={label}>
        {segments
          .filter(({ value }) => share(value) > 0)
          .map(({ id, label: name, valueLabel, color }) => (
            <li key={id} className="segmented-bar__item">
              <span
                className="segmented-bar__swatch"
                style={
                  color != null
                    ? ({ "--segment-color": color } as CSSProperties)
                    : undefined
                }
                aria-hidden
              />
              {name} <span className="segmented-bar__value">{valueLabel}</span>
            </li>
          ))}
      </ul>
    </div>
  );
}

function share(value: number): number {
  return Number.isFinite(value) ? Math.max(0, value) : 0;
}
