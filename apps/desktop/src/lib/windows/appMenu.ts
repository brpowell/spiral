import { listen } from "@tauri-apps/api/event";
import {
  CheckMenuItem,
  Menu,
  MenuItem,
  PredefinedMenuItem,
  Submenu,
} from "@tauri-apps/api/menu";
import { LINKED_PACKS_CHANGED_EVENT } from "./appearanceWindow";
import { stubLocaleMenuLabel } from "@/lib/i18n/appLocale";
import { t } from "@/lib/i18n/i18n";
import type { DevCdBurnerMenu } from "@/lib/cd/devCdBurner";
import { listItems } from "@/lib/tauri";

export interface AppMenuHandlers {
  addToLibrary: () => void;
  refreshLibraryMetadata: () => void;
  fetchMissingLyrics: () => void;
  newPlaylist: () => void;
  /** File → Connect a Device; only in builds that ship Settings › Devices. */
  connectDevice?: () => void;
  openPreferences: () => void;
  checkForUpdates: () => void;
  openAbout: () => void;
  openSkinMode: () => void;
  openAppearance: () => void;
  openEqualizer: () => void;
  openActivityLogs: () => void;
  reloadLinkedPacks: () => void;
  /** Custom chrome Spiral → Exit (macOS uses the system Quit item). */
  quit: () => void;
  /** DEV-only: toggle the Toast Lab window. */
  toggleToastLab?: () => void;
  toggleIconLab?: () => void;
  /** DEV-only: toggle the transport signature Sound Lab. */
  toggleSoundLab?: () => void;
  /** DEV-only: seed a fake pending update for UX testing. */
  simulateMockUpdate?: () => void;
  /** DEV-only: forget that the welcome screen was seen and reload, simulating a first launch. */
  resetOnboarding?: () => void;
  /** DEV-only: persist the stub locale and reload to prove catalog switching. */
  toggleStubLocale?: () => void;
  /** DEV-only: the simulated CD burner. */
  cdBurner?: DevCdBurnerMenu;
}

export type AppMenuBarId = "app" | "file" | "edit" | "view" | "developer";

const RELOAD_LINKED_PACKS_ID = "reload-linked-packs";

let reloadLinkedPacksItem: MenuItem | null = null;
let linkedPacksListenerBound = false;
let onboardingLocked = false;

async function hasLinkedPacks(): Promise<boolean> {
  try {
    const items = await listItems();
    return items.some((item) => item.zone === "linked");
  } catch (err) {
    console.error("Failed to check linked packs:", err);
    return false;
  }
}

/** Whether any packs are linked (View → Reload Linked Packs enablement). */
export async function linkedPacksAvailable(): Promise<boolean> {
  return hasLinkedPacks();
}

/** Enable/disable Reload Linked Packs based on whether any packs are linked. */
async function syncReloadLinkedPacksMenuEnabled(): Promise<void> {
  if (!reloadLinkedPacksItem) return;
  try {
    await reloadLinkedPacksItem.setEnabled(
      !onboardingLocked && (await hasLinkedPacks()),
    );
  } catch (err) {
    console.error("Failed to sync Reload Linked Packs menu state:", err);
  }
}

/**
 * Installs the native macOS app menu. Windows/Linux skip this and use
 * {@link WindowTitleBar} instead. While `onboarding` is true, anything that
 * changes the library or opens over the welcome steps is disabled.
 */
async function cdBurnerSubmenu(burner: DevCdBurnerMenu): Promise<Submenu> {
  const quirks = await Promise.all(
    burner.quirks.map(({ id, label }) =>
      CheckMenuItem.new({
        id: `cd-burner-quirk-${id}`,
        text: label,
        checked: burner.hasQuirk(id),
        action: () => burner.toggleQuirk(id),
      }),
    ),
  );
  return Submenu.new({
    id: "cd-burner",
    text: "CD Burner",
    items: [
      await MenuItem.new({
        id: "cd-burner-insert",
        text: "Insert Blank CD",
        accelerator: "CmdOrCtrl+Alt+B",
        action: burner.insertBlankCd,
      }),
      await MenuItem.new({
        id: "cd-burner-put-back",
        text: "Put the Disc Back",
        action: burner.putDiscBack,
      }),
      await MenuItem.new({
        id: "cd-burner-unplug",
        text: "Unplug the Burner",
        action: burner.unplug,
      }),
      await PredefinedMenuItem.new({ item: "Separator" }),
      await CheckMenuItem.new({
        id: "cd-burner-fast",
        text: "Fast Burns (10x)",
        checked: burner.isFast(),
        action: burner.toggleFast,
      }),
      await Submenu.new({
        id: "cd-burner-quirks",
        text: "Quirks for the Next Disc",
        items: quirks,
      }),
    ],
  });
}

export async function setupAppMenu(
  handlers: AppMenuHandlers,
  onboarding: boolean,
): Promise<void> {
  onboardingLocked = onboarding;
  const enabled = !onboarding;
  const about = await MenuItem.new({
    id: "about",
    text: t("menus:app.about"),
    action: handlers.openAbout,
  });
  const preferences = await MenuItem.new({
    id: "preferences",
    text: t("menus:app.preferences"),
    accelerator: "CmdOrCtrl+,",
    enabled,
    action: handlers.openPreferences,
  });
  const checkForUpdates = await MenuItem.new({
    id: "check-for-updates",
    text: t("common:updates.menu.check"),
    action: handlers.checkForUpdates,
  });
  const quit = await PredefinedMenuItem.new({ item: "Quit" });
  const aboutSeparator = await PredefinedMenuItem.new({ item: "Separator" });
  const spiralSeparator = await PredefinedMenuItem.new({ item: "Separator" });

  const spiralSubmenu = await Submenu.new({
    text: t("menus:app.name"),
    items: [
      about,
      checkForUpdates,
      aboutSeparator,
      preferences,
      spiralSeparator,
      quit,
    ],
  });

  const addToLibrary = await MenuItem.new({
    id: "add-to-library",
    text: t("menus:file.addToLibrary"),
    enabled,
    action: handlers.addToLibrary,
  });

  const newPlaylist = await MenuItem.new({
    id: "new-playlist",
    text: t("menus:file.newPlaylist"),
    enabled,
    action: handlers.newPlaylist,
  });

  const fileSeparator = await PredefinedMenuItem.new({ item: "Separator" });

  const refreshLibraryMetadata = await MenuItem.new({
    id: "refresh-library-metadata",
    text: t("menus:file.refreshLibraryMetadata"),
    enabled,
    action: handlers.refreshLibraryMetadata,
  });

  const fetchMissingLyrics = await MenuItem.new({
    id: "fetch-missing-lyrics",
    text: t("menus:file.fetchMissingLyrics"),
    enabled,
    action: handlers.fetchMissingLyrics,
  });

  const fileItems = [
    addToLibrary,
    newPlaylist,
    fileSeparator,
    refreshLibraryMetadata,
    fetchMissingLyrics,
  ];
  if (handlers.connectDevice) {
    fileItems.push(
      await PredefinedMenuItem.new({ item: "Separator" }),
      await MenuItem.new({
        id: "connect-device",
        text: t("menus:file.connectDevice"),
        enabled,
        action: handlers.connectDevice,
      }),
    );
  }

  const fileSubmenu = await Submenu.new({
    text: t("menus:bar.file"),
    items: fileItems,
  });

  const undo = await PredefinedMenuItem.new({ item: "Undo" });
  const redo = await PredefinedMenuItem.new({ item: "Redo" });
  const editSeparator = await PredefinedMenuItem.new({ item: "Separator" });
  const cut = await PredefinedMenuItem.new({ item: "Cut" });
  const copy = await PredefinedMenuItem.new({ item: "Copy" });
  const paste = await PredefinedMenuItem.new({ item: "Paste" });
  const selectAll = await PredefinedMenuItem.new({ item: "SelectAll" });

  const editSubmenu = await Submenu.new({
    text: t("menus:bar.edit"),
    items: [undo, redo, editSeparator, cut, copy, paste, selectAll],
  });

  const skinMode = await MenuItem.new({
    id: "skin-mode",
    text: t("menus:view.skinMode"),
    enabled,
    action: handlers.openSkinMode,
  });

  const appearance = await MenuItem.new({
    id: "appearance",
    text: t("menus:view.studio"),
    enabled,
    action: handlers.openAppearance,
  });

  const linked = await hasLinkedPacks();
  const reloadLinkedPacks = await MenuItem.new({
    id: RELOAD_LINKED_PACKS_ID,
    text: t("menus:view.reloadLinkedPacks"),
    accelerator: "CmdOrCtrl+Alt+R",
    enabled: enabled && linked,
    action: handlers.reloadLinkedPacks,
  });
  reloadLinkedPacksItem = reloadLinkedPacks;

  const viewSeparator = await PredefinedMenuItem.new({ item: "Separator" });

  const equalizer = await MenuItem.new({
    id: "equalizer",
    text: t("menus:view.equalizer"),
    enabled,
    action: handlers.openEqualizer,
  });

  const activityLogs = await MenuItem.new({
    id: "activity-logs",
    text: t("menus:view.activityLogs"),
    accelerator: "CmdOrCtrl+Shift+L",
    action: handlers.openActivityLogs,
  });

  const viewSubmenu = await Submenu.new({
    text: t("menus:bar.view"),
    items: [
      skinMode,
      appearance,
      reloadLinkedPacks,
      viewSeparator,
      equalizer,
      activityLogs,
    ],
  });

  const menuItems = [spiralSubmenu, fileSubmenu, editSubmenu, viewSubmenu];

  if (
    import.meta.env.DEV &&
    (handlers.toggleToastLab ||
      handlers.toggleSoundLab ||
      handlers.toggleIconLab ||
      handlers.simulateMockUpdate ||
      handlers.resetOnboarding ||
      handlers.toggleStubLocale ||
      handlers.cdBurner)
  ) {
    const developerItems = [];
    const labItems = [];
    if (handlers.toggleIconLab) {
      labItems.push(
        await MenuItem.new({
          id: "icon-lab",
          text: "Icon Lab",
          accelerator: "CmdOrCtrl+Alt+L",
          action: handlers.toggleIconLab,
        }),
      );
    }
    if (handlers.toggleSoundLab) {
      labItems.push(
        await MenuItem.new({
          id: "sound-lab",
          text: "Sound Lab",
          accelerator: "CmdOrCtrl+Alt+S",
          action: handlers.toggleSoundLab,
        }),
      );
    }
    if (handlers.toggleToastLab) {
      labItems.push(
        await MenuItem.new({
          id: "toast-lab",
          text: "Toast Lab",
          accelerator: "CmdOrCtrl+Shift+T",
          action: handlers.toggleToastLab,
        }),
      );
    }
    if (labItems.length > 0) {
      developerItems.push(
        await Submenu.new({ id: "labs", text: "Labs", items: labItems }),
      );
    }
    if (handlers.cdBurner) {
      developerItems.push(await cdBurnerSubmenu(handlers.cdBurner));
    }
    if (handlers.simulateMockUpdate) {
      developerItems.push(
        await MenuItem.new({
          id: "simulate-update",
          text: "Simulate Update…",
          action: handlers.simulateMockUpdate,
        }),
      );
    }
    if (handlers.resetOnboarding) {
      developerItems.push(
        await MenuItem.new({
          id: "reset-onboarding",
          text: "Reset welcome screen",
          action: handlers.resetOnboarding,
        }),
      );
    }
    if (handlers.toggleStubLocale) {
      developerItems.push(
        await MenuItem.new({
          id: "toggle-stub-locale",
          text: stubLocaleMenuLabel(),
          action: handlers.toggleStubLocale,
        }),
      );
    }
    const developerSubmenu = await Submenu.new({
      text: "Developer",
      items: developerItems,
    });
    menuItems.push(developerSubmenu);
  }

  const menu = await Menu.new({
    items: menuItems,
  });
  await menu.setAsAppMenu();

  if (!linkedPacksListenerBound) {
    linkedPacksListenerBound = true;
    void listen(LINKED_PACKS_CHANGED_EVENT, () => {
      void syncReloadLinkedPacksMenuEnabled();
    });
  }
}
