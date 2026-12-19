import { beforeEach, describe, expect, it, vi } from "vitest";

const items = vi.hoisted(() => new Map<string, { enabled?: boolean }>());
const submenus = vi.hoisted(
  () => [] as { id?: string; text: string; items: { id?: string }[] }[],
);

vi.mock("@tauri-apps/api/menu", () => {
  const stub = () => Promise.resolve({ setAsAppMenu: () => Promise.resolve() });
  return {
    Menu: { new: stub },
    PredefinedMenuItem: { new: stub },
    Submenu: {
      new: (options: {
        id?: string;
        text: string;
        items: { id?: string }[];
      }) => {
        submenus.push(options);
        return Promise.resolve({
          id: options.id,
          setAsAppMenu: () => Promise.resolve(),
        });
      },
    },
    MenuItem: {
      new: (options: { id: string; enabled?: boolean }) => {
        items.set(options.id, options);
        return Promise.resolve({
          id: options.id,
          setEnabled: () => Promise.resolve(),
        });
      },
    },
  };
});
vi.mock("@tauri-apps/api/event", () => ({
  listen: () => Promise.resolve(() => {}),
}));
vi.mock("./appearanceWindow", () => ({ LINKED_PACKS_CHANGED_EVENT: "linked" }));
vi.mock("@/lib/i18n/appLocale", () => ({ stubLocaleMenuLabel: () => "Stub" }));
vi.mock("@/lib/i18n/i18n", () => ({ t: (key: string) => key }));
vi.mock("@/lib/tauri", () => ({
  listItems: () => Promise.resolve([{ zone: "linked" }]),
}));

import { setupAppMenu, type AppMenuHandlers } from "./appMenu";

const handlers = new Proxy({}, { get: () => () => {} }) as AppMenuHandlers;
const enabledIds = () =>
  [...items].filter(([, item]) => item.enabled !== false).map(([id]) => id);

describe("setupAppMenu", () => {
  beforeEach(() => {
    items.clear();
    submenus.length = 0;
  });

  it("keeps only the safe items during onboarding", async () => {
    await setupAppMenu(handlers, true);
    expect(enabledIds()).toEqual(
      expect.arrayContaining(["about", "check-for-updates", "activity-logs"]),
    );
    for (const id of [
      "preferences",
      "add-to-library",
      "new-playlist",
      "refresh-library-metadata",
      "fetch-missing-lyrics",
      "skin-mode",
      "appearance",
      "reload-linked-packs",
      "equalizer",
      "connect-device",
    ]) {
      expect(items.get(id)?.enabled).toBe(false);
    }
  });

  it("enables everything once onboarding is done", async () => {
    await setupAppMenu(handlers, false);
    expect(enabledIds()).toEqual([...items.keys()]);
  });

  it("adds File → Connect a Device only with its handler", async () => {
    const withoutDevices = new Proxy(
      {},
      {
        get: (_target, key) => (key === "connectDevice" ? undefined : () => {}),
      },
    ) as AppMenuHandlers;
    await setupAppMenu(withoutDevices, false);
    expect(items.has("connect-device")).toBe(false);

    await setupAppMenu(handlers, true);
    expect(items.get("connect-device")?.enabled).toBe(false);
    const file = [...submenus]
      .reverse()
      .find((menu) => menu.text === "menus:bar.file");
    expect(file?.items.map((item) => item.id)).toContain("connect-device");
  });

  it("nests the dev labs under Developer → Labs", async () => {
    await setupAppMenu(handlers, false);

    const labs = submenus.find((menu) => menu.id === "labs");
    expect(labs?.items.map((item) => item.id)).toEqual([
      "icon-lab",
      "sound-lab",
      "toast-lab",
    ]);

    const developer = submenus.find((menu) => menu.text === "Developer");
    const developerIds = developer?.items.map((item) => item.id);
    expect(developerIds).toContain("labs");
    for (const lab of ["icon-lab", "sound-lab", "toast-lab"]) {
      expect(developerIds).not.toContain(lab);
    }
  });
});
