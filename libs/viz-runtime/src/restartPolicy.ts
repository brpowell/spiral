/** Restarts allowed within {@link RESTART_WINDOW_MS} before a layer gives up. */
export const RESTART_LIMIT = 3;
/** The window restarts are counted in. */
export const RESTART_WINDOW_MS = 30_000;
/**
 * How long a sandbox must keep drawing before its earlier failures are
 * forgotten. A pack that draws once and then dies every time would otherwise
 * restart forever.
 */
export const HEALTHY_AFTER_MS = 10_000;

export type RestartDecision = "restart" | "give-up";

/**
 * When to restart a visualizer sandbox after a fatal terminate (watchdog,
 * context loss, budgets, a crashed web process) and when to stop trying. One
 * policy per layer. A host that gives up shows its built-in visualizer
 * instead, and may report why.
 */
export class VizRestartPolicy {
  private failures: number[] = [];
  private gaveUp = false;
  private drawingSince: number | null = null;

  constructor(
    private readonly limit = RESTART_LIMIT,
    private readonly windowMs = RESTART_WINDOW_MS,
    private readonly healthyAfterMs = HEALTHY_AFTER_MS,
  ) {}

  /** The sandbox drew its first frame at `now`. */
  started(now: number): void {
    this.drawingSince = now;
  }

  /** The sandbox is still drawing at `now`. Call it as frames land. */
  drew(now: number): void {
    if (
      this.drawingSince !== null &&
      now - this.drawingSince >= this.healthyAfterMs
    ) {
      this.failures = [];
    }
  }

  /** The sandbox failed at `now` (before or after its first frame). */
  failed(now: number): RestartDecision {
    this.drawingSince = null;
    if (this.gaveUp) return "give-up";
    this.failures = this.failures.filter((at) => now - at < this.windowMs);
    if (this.failures.length >= this.limit) {
      this.gaveUp = true;
      return "give-up";
    }
    this.failures.push(now);
    return "restart";
  }

  /** Whether this layer has stopped restarting for good. */
  get givenUp(): boolean {
    return this.gaveUp;
  }
}
