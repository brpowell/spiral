/** How many times it goes all the way round. */
const TURNS = 6;
const SECONDS = 3.6;
/** How long the finger pushes, as a share of it all. */
const PUSH = 0.04;
/** Higher is a harder flick, and a longer glide at the end. */
const FALLOFF = 2.2;

/** Where the push leaves it, as a share of the way. */
const PUSHED = (PUSH * (FALLOFF + 1)) / (PUSH * (FALLOFF + 1) + 2 * (1 - PUSH));

/**
 * A disc standing on a table, flicked at its right edge: it whirls round like a
 * coin, slows down, and ends facing the way it did. Says how far round it is,
 * in radians, so many seconds in.
 */
export function flick(seconds: number): { angle: number; done: boolean } {
  const time = Math.min(1, Math.max(0, seconds / SECONDS));
  // Whole turns, so stopping is no jump.
  if (time === 1) return { angle: 0, done: true };
  const way =
    time < PUSH
      ? PUSHED * (time / PUSH) ** 2
      : 1 - (1 - PUSHED) * ((1 - time) / (1 - PUSH)) ** (FALLOFF + 1);
  return { angle: way * TURNS * Math.PI * 2, done: false };
}
