/** Subset of the Spiral design system's motion bundle (`src/vendor/spiral-motion`). */
interface SpiralMotionController {
  play(): void;
  replay(): void;
  pause(): void;
  /** Jumps to `beat` and draws it. */
  seek(beat: number): void;
  setSound(on: boolean): void;
  destroy(): void;
  /** Resolves when the reveal lands on the lockup. */
  finished: Promise<void>;
  duration: number;
  element: SVGSVGElement;
}

interface SpiralMotionOptions {
  autoplay?: boolean;
  sound?: boolean;
  loop?: boolean;
  speed?: number;
  reducedMotion?: "auto" | "ignore";
  colors?: { mark?: string; accent?: string };
  label?: string;
  onComplete?: () => void;
}

interface Window {
  Spiral?: {
    LogoReveal: {
      mount(el: Element, options?: SpiralMotionOptions): SpiralMotionController;
    };
    /** The glyph splits and turns half a turn a beat, over and over. */
    LogoLoader?: {
      mount(el: Element, options?: SpiralMotionOptions): SpiralMotionController;
    };
  };
}
