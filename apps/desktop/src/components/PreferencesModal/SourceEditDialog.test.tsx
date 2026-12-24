import { useState } from "react";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { GENERIC_ORGANIZE_PATH_SAMPLE } from "@/lib/files/organizePathFormat";
import type { Source } from "@/types/source";
import { SourceEditDialog } from "./SourceEditDialog";

vi.mock("@tauri-apps/api/path", () => ({
  homeDir: vi.fn().mockResolvedValue("/Users/me"),
}));

const source: Source = {
  id: 4,
  rootPath: "/Volumes/Big/Jazz",
  name: "Jazz",
  autoOrganize: false,
  pathFormat: null,
  importTarget: false,
  createdAt: "2026-01-01T00:00:00Z",
};

describe("SourceEditDialog", () => {
  // `act` runs every effect at once, which hides the timing tested here.
  beforeEach(() => vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", false));
  afterEach(() => vi.unstubAllGlobals());

  it("keeps a change made as soon as the dialog appears", async () => {
    let open: (source: Source) => void = () => {};
    function Harness() {
      const [requested, setRequested] = useState<Source | null>(null);
      open = setRequested;
      return (
        <SourceEditDialog
          source={requested}
          defaultFormat="{title}.{ext}"
          previewSample={GENERIC_ORGANIZE_PATH_SAMPLE}
          onClose={vi.fn()}
          onSave={vi.fn()}
          onCancelAdd={vi.fn()}
        />
      );
    }
    render(<Harness />);

    // Tick the box the moment it's in the page.
    let clicked = false;
    const observer = new MutationObserver(() => {
      const box = screen.queryByRole("checkbox");
      if (!box || clicked) return;
      clicked = true;
      fireEvent.click(box);
    });
    observer.observe(document.body, { childList: true, subtree: true });
    setTimeout(() => open(source), 0);
    await waitFor(() => expect(clicked).toBe(true));
    observer.disconnect();

    // Long enough for any late effect to have run.
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(screen.getByRole("checkbox")).toBeChecked();
  });
});
