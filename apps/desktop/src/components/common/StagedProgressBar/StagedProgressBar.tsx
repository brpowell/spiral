import type { CSSProperties } from "react";
import "@/components/common/ProgressBar/ProgressBar.css";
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
  /** Shown after the bar, as `ProgressBar` does. Its room is kept without one. */
  percent?: string | null;
  className?: string;
}

/** One bar for a job with several stages, each filling up in its turn. */
export function StagedProgressBar({
  label,
  stages,
  percent,
  className,
}: StagedProgressBarProps) {
  return (
    <div className={["progress-bar", className].filter(Boolean).join(" ")}>
      <div
        className="staged-progress"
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
      <span className="progress-bar__label staged-progress__percent">
        {percent}
      </span>
    </div>
  );
}
