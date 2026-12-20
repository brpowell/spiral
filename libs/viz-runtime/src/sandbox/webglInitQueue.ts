/**
 * WebKitGTK aborts the whole web process when two worker threads create WebGL
 * contexts at the same moment (ANGLE throws while `EGL_CreateContext` runs on
 * both). A host that runs on it passes `serializeWebglInit` so WebGL setup
 * takes turns; elsewhere WebGL workers start in parallel.
 */

let tail: Promise<void> = Promise.resolve();

/**
 * Run `init` once every earlier queued init has settled. A failed init still
 * frees the queue for the next one.
 */
export function queueWebglInit<T>(init: () => Promise<T>): Promise<T> {
  const result = tail.then(init);
  tail = result.then(
    () => undefined,
    () => undefined,
  );
  return result;
}
