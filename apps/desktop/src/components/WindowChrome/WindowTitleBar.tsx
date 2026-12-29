import {
  useEffect,
  useRef,
  useState,
  type MouseEvent,
  type ReactNode,
} from "react";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  ContextMenu,
  ContextMenuCheckboxItem,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuSubmenu,
} from "@/components/ContextMenu/ContextMenu";
import {
  IconClose,
  IconWindowMaximize,
  IconWindowMinimize,
  IconWindowRestore,
} from "@/components/icons";
import {
  linkedPacksAvailable,
  type AppMenuBarId,
  type AppMenuHandlers,
} from "@/lib/windows/appMenu";
import { LINKED_PACKS_CHANGED_EVENT } from "@/lib/windows/appearanceWindow";
import { stubLocaleMenuLabel } from "@/lib/i18n/appLocale";
import { t } from "@/lib/i18n/i18n";
import { useContextMenu } from "@/hooks/useContextMenu";
import { useDevCdBurnerStore } from "@/lib/cd/devCdBurner";
import { useOnboardingStore } from "@/store/useOnboardingStore";
import "./WindowTitleBar.css";

const MENU_ITEMS: { id: AppMenuBarId; label: string }[] = [
  { id: "app", label: t("menus:app.name") },
  { id: "file", label: t("menus:bar.file") },
  { id: "edit", label: t("menus:bar.edit") },
  { id: "view", label: t("menus:bar.view") },
  ...(import.meta.env.DEV
    ? [{ id: "developer" as const, label: "Developer" }]
    : []),
];

function runEditCommand(
  command: "undo" | "redo" | "cut" | "copy" | "paste" | "selectAll",
): void {
  document.execCommand(command === "selectAll" ? "selectAll" : command);
}

export interface WindowTitleBarProps {
  /** Shown in the title bar when menus are hidden (aux windows). Defaults to the app name. */
  title?: string;
  /**
   * When set, Spiral / File / Edit / View menus are shown (main library window).
   * They are hidden while onboarding is open; the bar stays a drag region.
   */
  handlers?: AppMenuHandlers;
  /** Hide maximize when the window is fixed-size (e.g. Equalizer). */
  showMaximize?: boolean;
}

export function WindowTitleBar({
  title = t("menus:app.name"),
  handlers,
  showMaximize = true,
}: WindowTitleBarProps) {
  const hasMenus = handlers != null;
  // macOS greys out its native menu during onboarding (see `setupAppMenu`);
  // this bar is ours, so it hides the menus and stays a drag region.
  const onboarding = useOnboardingStore((s) => s.open);
  const showMenus = hasMenus && !onboarding;
  const [maximized, setMaximized] = useState(false);
  const [activeMenu, setActiveMenu] = useState<AppMenuBarId | null>(null);
  const [reloadLinkedEnabled, setReloadLinkedEnabled] = useState(false);
  const menusRef = useRef<HTMLElement | null>(null);

  const {
    open,
    anchor,
    position,
    menuRef,
    openedWithKeyboard,
    closeMenu,
    openFromTrigger,
  } = useContextMenu({
    dismissExcludeRefs: [menusRef],
    triggerPlacement: "below-start",
    layoutDeps: [activeMenu, reloadLinkedEnabled],
  });

  useEffect(() => {
    const window = getCurrentWindow();
    let unlisten: (() => void) | undefined;

    void window.isMaximized().then(setMaximized);
    void window
      .onResized(() => {
        void window.isMaximized().then(setMaximized);
      })
      .then((fn) => {
        unlisten = fn;
      });

    return () => {
      unlisten?.();
    };
  }, []);

  useEffect(() => {
    if (!hasMenus) return;
    void linkedPacksAvailable().then(setReloadLinkedEnabled);
    const unlisten = listen(LINKED_PACKS_CHANGED_EVENT, () => {
      void linkedPacksAvailable().then(setReloadLinkedEnabled);
    });
    return () => {
      void unlisten.then((fn) => fn());
    };
  }, [hasMenus]);

  useEffect(() => {
    if (!open) setActiveMenu(null);
  }, [open]);

  useEffect(() => {
    if (showMenus) return;
    closeMenu();
    setActiveMenu(null);
  }, [showMenus, closeMenu]);

  const openMenu = (id: AppMenuBarId, el: HTMLElement, keyboard?: boolean) => {
    setActiveMenu(id);
    openFromTrigger(el, { keyboard });
  };

  const onMenuClick = (id: AppMenuBarId, e: MouseEvent<HTMLButtonElement>) => {
    e.stopPropagation();
    const el = e.currentTarget;
    if (activeMenu === id) {
      closeMenu();
      setActiveMenu(null);
      return;
    }
    openMenu(id, el, e.detail === 0);
  };

  const onMenuEnter = (id: AppMenuBarId, e: MouseEvent<HTMLButtonElement>) => {
    if (activeMenu === null || activeMenu === id) return;
    openMenu(id, e.currentTarget);
  };

  const onDragDoubleClick = () => {
    if (!showMaximize) return;
    void getCurrentWindow().toggleMaximize();
  };

  const run = (action: () => void) => () => {
    closeMenu();
    setActiveMenu(null);
    action();
  };

  let menuContent: ReactNode = null;
  if (handlers && activeMenu === "app") {
    menuContent = (
      <>
        <ContextMenuItem
          label={t("menus:app.about")}
          onClick={run(handlers.openAbout)}
        />
        <ContextMenuItem
          label={t("common:updates.menu.check")}
          onClick={run(handlers.checkForUpdates)}
        />
        <ContextMenuSeparator />
        <ContextMenuItem
          label={t("menus:app.preferences")}
          onClick={run(handlers.openPreferences)}
        />
        <ContextMenuSeparator />
        <ContextMenuItem
          label={t("menus:file.exit")}
          onClick={run(handlers.quit)}
        />
      </>
    );
  } else if (handlers && activeMenu === "file") {
    menuContent = (
      <>
        <ContextMenuItem
          label={t("menus:file.addToLibrary")}
          onClick={run(handlers.addToLibrary)}
        />
        <ContextMenuItem
          label={t("menus:file.newPlaylist")}
          onClick={run(handlers.newPlaylist)}
        />
        <ContextMenuSeparator />
        <ContextMenuItem
          label={t("menus:file.refreshLibraryMetadata")}
          onClick={run(handlers.refreshLibraryMetadata)}
        />
        <ContextMenuItem
          label={t("menus:file.fetchMissingLyrics")}
          onClick={run(handlers.fetchMissingLyrics)}
        />
        {handlers.connectDevice ? (
          <>
            <ContextMenuSeparator />
            <ContextMenuItem
              label={t("menus:file.connectDevice")}
              onClick={run(handlers.connectDevice)}
            />
          </>
        ) : null}
      </>
    );
  } else if (handlers && activeMenu === "edit") {
    menuContent = (
      <>
        <ContextMenuItem
          label={t("menus:edit.undo")}
          onClick={run(() => runEditCommand("undo"))}
        />
        <ContextMenuItem
          label={t("menus:edit.redo")}
          onClick={run(() => runEditCommand("redo"))}
        />
        <ContextMenuSeparator />
        <ContextMenuItem
          label={t("menus:edit.cut")}
          onClick={run(() => runEditCommand("cut"))}
        />
        <ContextMenuItem
          label={t("menus:edit.copy")}
          onClick={run(() => runEditCommand("copy"))}
        />
        <ContextMenuItem
          label={t("menus:edit.paste")}
          onClick={run(() => runEditCommand("paste"))}
        />
        <ContextMenuItem
          label={t("menus:edit.selectAll")}
          onClick={run(() => runEditCommand("selectAll"))}
        />
      </>
    );
  } else if (handlers && activeMenu === "view") {
    menuContent = (
      <>
        <ContextMenuItem
          label={t("menus:view.skinMode")}
          onClick={run(handlers.openSkinMode)}
        />
        <ContextMenuItem
          label={t("menus:view.studio")}
          onClick={run(handlers.openAppearance)}
        />
        <ContextMenuItem
          label={t("menus:view.reloadLinkedPacks")}
          disabled={!reloadLinkedEnabled}
          onClick={run(handlers.reloadLinkedPacks)}
        />
        <ContextMenuSeparator />
        <ContextMenuItem
          label={t("menus:view.equalizer")}
          onClick={run(handlers.openEqualizer)}
        />
        <ContextMenuItem
          label={t("menus:view.activityLogs")}
          onClick={run(handlers.openActivityLogs)}
        />
      </>
    );
  } else if (
    handlers &&
    activeMenu === "developer" &&
    (handlers.toggleToastLab ||
      handlers.toggleSoundLab ||
      handlers.toggleIconLab ||
      handlers.simulateMockUpdate ||
      handlers.resetOnboarding ||
      handlers.toggleStubLocale ||
      handlers.cdBurner)
  ) {
    menuContent = (
      <>
        {handlers.toggleIconLab ||
        handlers.toggleSoundLab ||
        handlers.toggleToastLab ? (
          <ContextMenuSubmenu label="Labs">
            {handlers.toggleIconLab ? (
              <ContextMenuItem
                label="Icon Lab"
                onClick={run(handlers.toggleIconLab)}
              />
            ) : null}
            {handlers.toggleSoundLab ? (
              <ContextMenuItem
                label="Sound Lab"
                onClick={run(handlers.toggleSoundLab)}
              />
            ) : null}
            {handlers.toggleToastLab ? (
              <ContextMenuItem
                label="Toast Lab"
                onClick={run(handlers.toggleToastLab)}
              />
            ) : null}
          </ContextMenuSubmenu>
        ) : null}
        {handlers.cdBurner ? (
          <DevCdBurnerSubmenu burner={handlers.cdBurner} run={run} />
        ) : null}
        {handlers.simulateMockUpdate ? (
          <ContextMenuItem
            label="Simulate Update…"
            onClick={run(handlers.simulateMockUpdate)}
          />
        ) : null}
        {handlers.resetOnboarding ? (
          <ContextMenuItem
            label="Reset welcome screen"
            onClick={run(handlers.resetOnboarding)}
          />
        ) : null}
        {handlers.toggleStubLocale ? (
          <ContextMenuItem
            label={stubLocaleMenuLabel()}
            onClick={run(handlers.toggleStubLocale)}
          />
        ) : null}
      </>
    );
  }

  const restoreLabel = t("menus:window.restore");
  const maximizeLabel = t("menus:window.maximize");
  const maximizeOrRestore = maximized ? restoreLabel : maximizeLabel;

  return (
    <div className="window-titlebar" role="banner">
      <div
        className="window-titlebar__drag"
        data-tauri-drag-region="deep"
        onDoubleClick={onDragDoubleClick}
      >
        {hasMenus ? null : (
          <span className="window-titlebar__title">{title}</span>
        )}

        {showMenus ? (
          <nav
            ref={menusRef}
            className="window-titlebar__menus"
            aria-label={t("menus:bar.applicationAria")}
            data-tauri-drag-region="false"
          >
            {MENU_ITEMS.map((item) => (
              <button
                key={item.id}
                type="button"
                className={[
                  "window-titlebar__menu-btn",
                  activeMenu === item.id
                    ? "window-titlebar__menu-btn--active"
                    : "",
                ]
                  .filter(Boolean)
                  .join(" ")}
                aria-expanded={activeMenu === item.id}
                aria-haspopup="menu"
                onClick={(e) => onMenuClick(item.id, e)}
                onMouseEnter={(e) => onMenuEnter(item.id, e)}
              >
                {item.label}
              </button>
            ))}
          </nav>
        ) : null}
      </div>

      <div className="window-titlebar__controls" data-tauri-drag-region="false">
        <button
          type="button"
          className="window-titlebar__control"
          aria-label={t("menus:window.minimize")}
          title={t("menus:window.minimize")}
          onClick={() => void getCurrentWindow().minimize()}
        >
          <IconWindowMinimize />
        </button>
        {showMaximize ? (
          <button
            type="button"
            className="window-titlebar__control"
            aria-label={maximizeOrRestore}
            title={maximizeOrRestore}
            onClick={() => void getCurrentWindow().toggleMaximize()}
          >
            {maximized ? <IconWindowRestore /> : <IconWindowMaximize />}
          </button>
        ) : null}
        <button
          type="button"
          className="window-titlebar__control window-titlebar__control--close"
          aria-label={t("menus:window.close")}
          title={t("menus:window.close")}
          onClick={() => void getCurrentWindow().close()}
        >
          <IconClose />
        </button>
      </div>

      {showMenus ? (
        <ContextMenu
          open={open && activeMenu != null}
          anchor={anchor}
          position={position}
          menuRef={menuRef}
          focusFirstItem={openedWithKeyboard}
        >
          {menuContent}
        </ContextMenu>
      ) : null}
    </div>
  );
}

/** DEV-only: Developer → CD Burner. The toggles keep the menu open. */
function DevCdBurnerSubmenu({
  burner,
  run,
}: {
  burner: NonNullable<AppMenuHandlers["cdBurner"]>;
  run: (action: () => void) => () => void;
}) {
  const { quirks, fast } = useDevCdBurnerStore();
  return (
    <ContextMenuSubmenu label="CD Burner">
      <ContextMenuItem
        label="Insert Blank CD"
        onClick={run(() => void burner.insertBlankCd())}
      />
      <ContextMenuItem
        label="Put the Disc Back"
        onClick={run(() => void burner.putDiscBack())}
      />
      <ContextMenuItem
        label="Unplug the Burner"
        onClick={run(() => void burner.unplug())}
      />
      <ContextMenuSeparator />
      <ContextMenuCheckboxItem
        label="Fast Burns (10x)"
        checked={fast}
        onClick={burner.toggleFast}
      />
      <ContextMenuSubmenu label="Quirks for the Next Disc">
        {burner.quirks.map(({ id, label }) => (
          <ContextMenuCheckboxItem
            key={id}
            label={label}
            checked={quirks.includes(id)}
            onClick={() => burner.toggleQuirk(id)}
          />
        ))}
      </ContextMenuSubmenu>
    </ContextMenuSubmenu>
  );
}
