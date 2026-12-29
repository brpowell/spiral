import { act, useRef } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useTrackListVirtualizer } from "./useTrackListVirtualizer";

(
  globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
).IS_REACT_ACT_ENVIRONMENT = true;

interface ListProps {
  scrollRef: React.RefObject<HTMLDivElement | null>;
  enabled: boolean;
  count: number;
}

function List({ scrollRef, enabled, count }: ListProps) {
  const listRef = useRef<HTMLDivElement>(null);
  const bodyRef = useRef<HTMLOListElement>(null);
  useTrackListVirtualizer({
    enabled,
    count,
    listRef,
    bodyRef,
    scrollRef,
    estimateSize: 40,
  });
  return (
    <div ref={listRef}>
      <ol ref={bodyRef} />
    </div>
  );
}

/** Like the detail views: the scroller is a parent of the list, so its ref is set after the list's effects first run. */
function Page(props: Omit<ListProps, "scrollRef">) {
  const scrollRef = useRef<HTMLDivElement>(null);
  return (
    <div ref={scrollRef} data-testid="page">
      <List {...props} scrollRef={scrollRef} />
    </div>
  );
}

describe("useTrackListVirtualizer in a page scroller", () => {
  let root: Root;
  let container: HTMLDivElement;
  const scrollTo = vi.fn(function (
    this: Element,
    options?: ScrollToOptions | number,
  ) {
    if (typeof options === "object" && options.top != null) {
      this.scrollTop = options.top;
    }
  });
  const originalScrollTo = Element.prototype.scrollTo;

  beforeEach(() => {
    vi.stubGlobal(
      "ResizeObserver",
      class {
        observe() {}
        unobserve() {}
        disconnect() {}
      },
    );
    Element.prototype.scrollTo = scrollTo as typeof originalScrollTo;
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
    scrollTo.mockClear();
    Element.prototype.scrollTo = originalScrollTo;
    vi.unstubAllGlobals();
  });

  const render = (enabled: boolean, count: number) =>
    act(() => root.render(<Page enabled={enabled} count={count} />));
  const page = () =>
    container.querySelector<HTMLElement>('[data-testid="page"]')!;

  it("never scrolls the page for a list too short to virtualize", () => {
    render(false, 17);
    page().scrollTop = 254;

    render(false, 17);

    expect(page().scrollTop).toBe(254);
    expect(scrollTo).not.toHaveBeenCalled();
  });

  it("keeps the scroll position when a list grows enough to virtualize", () => {
    render(false, 40);
    page().scrollTop = 254;

    render(true, 41);

    // It did attach, so this is not passing for lack of a scroll.
    expect(scrollTo).toHaveBeenCalled();
    expect(page().scrollTop).toBe(254);
  });
});
