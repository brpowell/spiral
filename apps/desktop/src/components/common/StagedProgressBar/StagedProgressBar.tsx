import type { CSSProperties } from "react";
import "./StagedProgressBar.css";

export interface ProgressStage {
  /** Identifies the stage in its bar. */
  id: string;
  /** How wide the stage is next to the others. */
  weight: number;
  /** How much of the stage is done, from 0 to 1. */
  done: number;
  /** Under way, but there's no telling how far along: the stage pulses. */
  waiting?: boolean;
}

export interface StagedProgressBarProps {
  /** What is in progress, for screen readers. */
  label: string;
  /** In order. Keep them the same from start to end so the bar holds still. */
  stages: readonly ProgressStage[];
  className?: string;
}

/** One bar for a job with several stages, each filling up in its turn. */
export function StagedProgressBar({
  label,
  stages,
  className,
}: StagedProgressBarProps) {
  return (
    <div
      className={["staged-progress", className].filter(Boolean).join(" ")}
      role="progressbar"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={stages.length}
      aria-valuenow={stages.filter(({ done }) => done >= 1).length}
    >
      {stages.map(({ id, weight, done, waiting }) => (
        <div
          key={id}
          className={[
            "staged-progress__stage",
            waiting ? "staged-progress__stage--waiting" : null,
          ]
            .filter(Boolean)
            .join(" ")}
          style={
            {
              "--stage-weight": weight,
              "--stage-done": `${Math.min(1, Math.max(0, done)) * 100}%`,
            } as CSSProperties
          }
        />
      ))}
    </div>
  );
}
