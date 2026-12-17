/** Failures in a row, with no healthy stretch between, before a layer gives up. */
export const RESTART_LIMIT = 3;
/** Restarts a layer gets in its lifetime, however healthy it is in between. */
export const LIFETIME_RESTART_LIMIT = 10;
/**
 * How long a sandbox must keep drawing before the failures in a row are
 * forgotten. Only drawing clears them: waiting doesn't.
 */
export const HEALTHY_AFTER_MS = 10_000;
/** The wait before the first restart; it doubles with each one after. */
export const RESTART_BACKOFF_MS = 500;
/** The longest wait between restarts. */
export const MAX_RESTART_BACKOFF_MS = 30_000;

export type RestartDecision =
  { action: "restart"; delayMs: number } | { action: "give-up" };

/**
 * When to restart a visualizer sandbox after a fatal terminate (watchdog,
 * context loss, budgets, a crashed web process) and when to stop trying. One
 * policy per layer. A host that gives up shows its built-in visualizer
 * instead, and may report why.
 *
 * A layer gives up after {@link RESTART_LIMIT} failures in a row, or after
 * {@link LIFETIME_RESTART_LIMIT} restarts in all, and waits longer before
 * each restart. So a pack that fails slowly, or draws for a while and then
 * throws, can't restart forever.
 */
export class VizRestartPolicy {
  private inARow = 0;
  private restarts = 0;
  private gaveUp = false;
  private drawingSince: number | null = null;

  constructor(
    private readonly limit = RESTART_LIMIT,
    private readonly lifetimeLimit = LIFETIME_RESTART_LIMIT,
    private readonly healthyAfterMs = HEALTHY_AFTER_MS,
  ) {}

  /** The sandbox drew its first frame at `now`. */
  started(now: number): void {
    this.drawingSince = now;
  }

  /**
   * The sandbox put a frame on screen at `now`. Call it from the host's
   * rendered-bitmap path (`onFrame`), not when a frame is sent.
   */
  drew(now: number): void {
    if (this.drawingSince === null) this.drawingSince = now;
    if (now - this.drawingSince >= this.healthyAfterMs) this.inARow = 0;
  }

  /** The sandbox failed at `now` (before or after its first frame). */
  failed(_now: number): RestartDecision {
    this.drawingSince = null;
    if (this.gaveUp) return { action: "give-up" };
    this.inARow += 1;
    if (this.inARow > this.limit || this.restarts >= this.lifetimeLimit) {
      this.gaveUp = true;
      return { action: "give-up" };
    }
    const delayMs = Math.min(
      MAX_RESTART_BACKOFF_MS,
      RESTART_BACKOFF_MS * 2 ** this.restarts,
    );
    this.restarts += 1;
    return { action: "restart", delayMs };
  }

  /** Whether this layer has stopped restarting for good. */
  get givenUp(): boolean {
    return this.gaveUp;
  }
}
