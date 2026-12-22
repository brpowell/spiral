import { useEffect, useRef, useState } from "react";

/**
 * Keeps a 3D scene in `hostRef`'s element, mounted again whenever `mount`
 * changes, so memoize it. three.js is large: `mount` should import the scene.
 * `failed` where it can't be drawn, for showing something else.
 */
export function useScene3d<S extends { dispose(): void }>(
  mount: (host: HTMLElement, onLost: () => void) => Promise<S | null>,
) {
  const hostRef = useRef<HTMLDivElement>(null);
  const sceneRef = useRef<S | null>(null);
  const [failed, setFailed] = useState(
    () => typeof WebGL2RenderingContext === "undefined",
  );

  useEffect(() => {
    const host = hostRef.current;
    if (!host || typeof WebGL2RenderingContext === "undefined") return;
    setFailed(false);
    let cancelled = false;
    const drop = () => {
      sceneRef.current?.dispose();
      sceneRef.current = null;
    };
    const fail = () => {
      drop();
      setFailed(true);
    };
    mount(host, fail)
      .then((scene) => {
        if (cancelled) {
          scene?.dispose();
          return;
        }
        sceneRef.current = scene;
        if (!scene) fail();
      })
      .catch((error: unknown) => {
        console.error("Couldn't draw the scene:", error);
        if (!cancelled) fail();
      });
    return () => {
      cancelled = true;
      drop();
    };
  }, [mount]);

  return { hostRef, sceneRef, failed };
}
