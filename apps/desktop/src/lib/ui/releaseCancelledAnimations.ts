/**
 * WebKit never frees an element that `Element.animate()` has run on, nor
 * anything inside it, while the animation still has a target or a finish
 * handler, even once it's cancelled. Motion animates pages, dialogs and toasts
 * that way and cancels each animation when it's done or interrupted, so
 * without this every one of them stays in memory. CSS transitions and
 * keyframes aren't affected.
 *
 * Makes `cancel()` final: an animation can't be replayed after it.
 */
export function installReleaseCancelledAnimations(): void {
  if (typeof Animation === "undefined") return;
  const { prototype } = Animation;
  const cancel = prototype.cancel;
  prototype.cancel = function (this: Animation) {
    cancel.call(this);
    this.onfinish = null;
    if (this.effect instanceof KeyframeEffect) this.effect.target = null;
  };
}
