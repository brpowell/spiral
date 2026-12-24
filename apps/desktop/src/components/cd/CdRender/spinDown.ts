const FULL_TURN = Math.PI * 2;
/** How long it takes to stop from full speed, in seconds, give or take. */
const STOP_SECONDS = 5;
/** Slower than full speed it stops sooner, but never in less than this. */
const SHORTEST_STOP_SECONDS = 1.5;
/** The share of its first speed that `glide` averages. */
const AVERAGE_SPEED = 0.4;

/**
 * Stops a disc that's at `angle`, turning at `speed`, upright: at a whole
 * turn. It eases off, then glides to a halt, with no jolt at either end. Says
 * where it is and how fast it turns, in radians, so many seconds in.
 */
export function spinDown(angle: number, speed: number, fullSpeed: number) {
  const nominal = Math.max(
    SHORTEST_STOP_SECONDS,
    STOP_SECONDS * Math.min(1, speed / fullSpeed),
  );
  // On to the next time it's upright, taking that much longer.
  const end =
    Math.ceil((angle + AVERAGE_SPEED * speed * nominal) / FULL_TURN) *
    FULL_TURN;
  const distance = end - angle;
  const duration = distance / (AVERAGE_SPEED * speed);

  return (seconds: number) => {
    const left = Math.max(0, 1 - seconds / duration);
    if (left === 0) return { angle: 0, speed: 0, done: true };
    // The speed is `left³ (4 - 3 left)` of the first; this is its integral.
    const ahead = (left ** 4 - 0.6 * left ** 5) / AVERAGE_SPEED;
    return {
      angle: (end - distance * ahead) % FULL_TURN,
      speed: speed * left ** 3 * (4 - 3 * left),
      done: false,
    };
  };
}
