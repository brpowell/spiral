import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useRelativeDate } from "./useRelativeDate";

describe("useRelativeDate", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it("keeps up as time passes", () => {
    const whenMs = Date.now();
    const { result } = renderHook(() => useRelativeDate(whenMs));
    expect(result.current).toBe("just now");
    act(() => {
      vi.advanceTimersByTime(2 * 60 * 1000);
    });
    expect(result.current).toBe("2 minutes ago");
  });

  it("is null without a date, and sets no timer", () => {
    const { result } = renderHook(() => useRelativeDate(null));
    expect(result.current).toBeNull();
    expect(vi.getTimerCount()).toBe(0);
  });
});
