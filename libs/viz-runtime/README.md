# viz-runtime

The visualizer runtime every Spiral client shares: the contract draw modules are written against,
and the Worker + OffscreenCanvas sandbox pack code runs in. The desktop app and the iOS app's
locked-down WKWebView run this same code. It never talks to Tauri or a native bridge; a host
supplies what it needs.

| File | What it is |
| --- | --- |
| `frame.ts`, `track.ts` | The `VizFrame` a draw module receives, and the track on it |
| `analyserFrame.ts` | A `VizFrame`'s audio from one `libs/analyser` frame (384 bytes), refusing any other shape |
| `sandbox/SandboxedVizRenderer.ts` | Host side: loads source, starts the worker, posts frames, checks what comes back, runs the watchdog |
| `sandbox/vizRenderer.worker.ts` | Worker side: CSP probe, globals lockdown, source guard, then the pack module |
| `restartPolicy.ts` | When to restart a failed sandbox and when to give up and show the built-in visualizer |

## What a host supplies

- `loadSource(visualizerId, entry)`: the entry module's text. The desktop reads the installed
  pack; iOS reads its cache by hash. Whatever it returns still goes through the source guard and
  the size budget on the host, and again in the worker. There is no way around them.
- The worker CSP header `VIZ_WORKER_CSP` on the worker script's response. Without it the worker's
  probe fails and it refuses to load pack code.
- `serializeWebglInit` on WebKitGTK, where two WebGL contexts starting at once crash the web
  process.

## What it checks

Pack code can make the worker post anything, so the host treats every worker message as hostile:
it rebuilds each message from the fields it expects, refuses a `ready` for another layer, cuts
error text (including errors thrown outside the worker's handler) to 512 characters without
control, line-separator or bidi characters, and terminates a worker whose bitmap is bigger than
the canvas it was given. A WebGL first frame gets the init budget instead of the frame budget,
because a cold WebGL start compiles its shaders on the first draw.

A host restarts a failed sandbox with `VizRestartPolicy`. It calls `started()` from `onFirstFrame`,
`drew()` from `onFrame` (each bitmap that reaches the screen) and `failed()` on terminate, and
waits the `delayMs` it returns. It gives up after three failures in a row or ten restarts in all.

`apps/desktop/src/components/visualizer/viz-contract.md` describes the sandbox in full.

## Building and testing

There is no package of its own to install: the desktop resolves `@spiral/viz-runtime` to `src/`
(`apps/desktop/vite.config.ts`, `tsconfig.json`), and its imports (`three`, `acorn`) come from
`apps/desktop/node_modules`. Its tests run with the desktop's unit tests:

```bash
cd apps/desktop && npx vitest run --project unit ../../libs/viz-runtime
```
