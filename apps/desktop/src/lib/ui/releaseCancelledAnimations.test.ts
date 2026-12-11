import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { installReleaseCancelledAnimations } from "./releaseCancelledAnimations";

class FakeKeyframeEffect {
  target: object | null = {};
}

describe("installReleaseCancelledAnimations", () => {
  const nativeCancel = vi.fn();

  beforeEach(() => {
    nativeCancel.mockReset();
    vi.stubGlobal("KeyframeEffect", FakeKeyframeEffect);
    vi.stubGlobal(
      "Animation",
      class {
        onfinish: (() => void) | null = null;
        effect: unknown = new FakeKeyframeEffect();
        cancel() {
          nativeCancel(this);
        }
      },
    );
    installReleaseCancelledAnimations();
  });

  afterEach(() => {
    vi.unstubAllGlobals();
  });

  const targetOf = (animation: Animation) =>
    (animation.effect as KeyframeEffect).target;

  it("releases the target and finish handler when cancelled", () => {
    const animation = new Animation();
    animation.onfinish = () => {};

    animation.cancel();

    expect(nativeCancel).toHaveBeenCalledExactlyOnceWith(animation);
    expect(animation.onfinish).toBeNull();
    expect(targetOf(animation)).toBeNull();
  });

  // As Motion does.
  it("lets a finish handler that cancels run to the end", () => {
    const animation = new Animation();
    const done = vi.fn();
    animation.onfinish = () => {
      animation.cancel();
      done();
    };

    animation.onfinish(new Event("finish") as AnimationPlaybackEvent);

    expect(done).toHaveBeenCalledOnce();
    expect(animation.onfinish).toBeNull();
  });

  it("leaves an animation that isn't cancelled", () => {
    const animation = new Animation();
    const onfinish = () => {};
    animation.onfinish = onfinish;

    expect(animation.onfinish).toBe(onfinish);
    expect(targetOf(animation)).not.toBeNull();
  });

  it("cancels an animation that has no effect", () => {
    const animation = new Animation();
    animation.effect = null;

    expect(() => animation.cancel()).not.toThrow();
    expect(nativeCancel).toHaveBeenCalledOnce();
  });

  it("does nothing where there is no Animation", () => {
    vi.stubGlobal("Animation", undefined);

    expect(() => installReleaseCancelledAnimations()).not.toThrow();
  });
});
