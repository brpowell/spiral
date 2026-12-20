import React, { useEffect } from "react";
import ReactDOM from "react-dom/client";
import { emit } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { I18nextProvider } from "react-i18next";
import { WINDOW_READY_EVENT } from "./lib/windows/appWindows";
import App from "./App";
import { AboutApp } from "./windows/AboutApp";
import { ActivityLogsApp } from "./windows/ActivityLogsApp";
import { AppearanceApp } from "./windows/AppearanceApp";
import { EqualizerApp } from "./windows/EqualizerApp";
import { SkinModeApp } from "./windows/SkinModeApp";
import { initPlayerStoreBridge } from "./lib/playback/playerStoreBridge";
import { initSkinBridge } from "./lib/skin/skinBridge";
import { initThemeBridge } from "./lib/theme/themeBridge";
import { initVisualizerBridge } from "./lib/visualizer/visualizerBridge";
import { initEqBridge } from "./lib/equalizer/eqBridge";
import { bootstrapSkin } from "./lib/skin/skinBootstrap";
import { bootstrapSkinAux } from "./lib/skin/auxWindow/skinAuxBootstrap";
import { emitSkinAuxReady } from "./lib/skin/auxWindow/skinAuxEvents";
import {
  preloadSkinSwitchAssets,
  preloadSkinViewAssets,
} from "./lib/skin/skinViewAssetPreload";
import { resolveAuxStartupRequirements } from "./lib/skin/auxWindow/skinAuxStartupRequirements";
import { usePlaylistStore } from "./store/usePlaylistStore";
import { useSkinStore } from "./store/useSkinStore";
import { bootstrapTheme } from "./lib/theme/themeBootstrap";
import { showOnboardingSplash } from "./lib/onboardingSplash";
import { bootstrapVisualizer } from "./lib/visualizer/visualizerBootstrap";
import { bootstrapEqualizer } from "./lib/equalizer/equalizerBootstrap";
import { bootstrapPlaybackSettings } from "./lib/playback/playbackSettingsBootstrap";
import { ToastLabApp } from "./windows/ToastLabApp";
import {
  initCrashHandlers,
  installCrashDevConsole,
} from "./lib/activity/crashReport";
import { installToastDevConsole } from "./lib/toast/toastDevConsole";
import { installReleaseCancelledAnimations } from "./lib/ui/releaseCancelledAnimations";
import { installDevUserTimingGuard } from "./lib/dev/devUserTimingGuard";
import {
  bootstrapWindowRole,
  getSkinAuxContext,
  isAboutWindow,
  isActivityLogsWindow,
  isAppearanceWindow,
  isEqualizerWindow,
  isAnySkinWindow,
  isSkinAuxWindow,
  isSkinModeWindow,
  isIconLabWindow,
  isToastLabWindow,
  isSoundLabWindow,
} from "./lib/windows/windowRole";
import { applyCustomWindowChrome } from "./lib/windows/windowChrome";
import { i18n } from "./lib/i18n/i18n";
import "./styles/fonts.css";
import "./styles/theme.css";
import "./styles/scrollbars.css";

const root = document.getElementById("root") as HTMLElement;

/**
 * Signals openers that this webview's effects (event listeners) have run.
 * Deferred so React Strict Mode's setup/cleanup/setup pass settles first.
 */
function WindowReadySignal() {
  useEffect(() => {
    let label: string;
    try {
      label = getCurrentWindow().label;
    } catch {
      return;
    }
    const timer = window.setTimeout(() => {
      void emit(WINDOW_READY_EVENT, { label });
    }, 0);
    // The main window starts hidden; reveal it once React has committed.
    // Not requestAnimationFrame: WebKit never fires it for a hidden window.
    let showTimer = 0;
    if (label === "main") {
      showTimer = window.setTimeout(() => {
        void getCurrentWindow().show();
      }, 0);
    }
    return () => {
      window.clearTimeout(timer);
      window.clearTimeout(showTimer);
    };
  }, []);
  return null;
}

function renderRoot(node: React.ReactNode) {
  ReactDOM.createRoot(root).render(
    <React.StrictMode>
      <I18nextProvider i18n={i18n}>
        {node}
        <WindowReadySignal />
      </I18nextProvider>
    </React.StrictMode>,
  );
}

async function start() {
  initCrashHandlers();
  installCrashDevConsole();
  installToastDevConsole();
  installDevUserTimingGuard();
  installReleaseCancelledAnimations();
  if (import.meta.env.DEV) {
    const { installSoundDevConsole } =
      await import("./lib/dev/soundDevConsole");
    installSoundDevConsole();
    const { installStage } = await import("./lib/dev/stage");
    installStage();
  }

  const role = await bootstrapWindowRole();

  // Library + secondary utility windows (not skins — already frameless).
  if (
    role === "main" ||
    role === "appearance" ||
    role === "equalizer" ||
    role === "activity-logs" ||
    role === "about" ||
    role === "toast-lab" ||
    role === "sound-lab" ||
    role === "icon-lab"
  ) {
    await applyCustomWindowChrome();
  }

  if (isToastLabWindow()) {
    await bootstrapTheme();
    await initThemeBridge(role);
    renderRoot(<ToastLabApp />);
    return;
  }

  if (import.meta.env.DEV && isSoundLabWindow()) {
    await bootstrapTheme();
    await initThemeBridge(role);
    const { SoundLabApp } = await import("./windows/SoundLabApp");
    renderRoot(<SoundLabApp />);
    return;
  }

  if (import.meta.env.DEV && isIconLabWindow()) {
    await bootstrapTheme();
    await initThemeBridge(role);
    const { IconLabApp } = await import("./windows/IconLabApp");
    renderRoot(<IconLabApp />);
    return;
  }

  if (isAboutWindow()) {
    await bootstrapTheme();
    await initThemeBridge(role);

    renderRoot(<AboutApp />);
    return;
  }

  if (isActivityLogsWindow()) {
    await bootstrapTheme();
    await initThemeBridge(role);

    renderRoot(<ActivityLogsApp />);
    return;
  }

  if (isEqualizerWindow()) {
    await bootstrapTheme();
    await bootstrapEqualizer();
    await initThemeBridge(role);
    await initEqBridge(role);

    renderRoot(<EqualizerApp />);
    return;
  }

  if (isSkinAuxWindow()) {
    await bootstrapSkinAux();
    const auxContext = getSkinAuxContext();
    const activePack = useSkinStore.getState().activePack;
    const needs =
      activePack && auxContext
        ? resolveAuxStartupRequirements(activePack, auxContext.viewId)
        : null;

    if (needs?.theme) {
      await bootstrapTheme();
      await initThemeBridge(role);
    }
    if (needs?.visualizer) {
      await bootstrapVisualizer();
      await initVisualizerBridge(role);
    }
    if (activePack && auxContext) {
      await preloadSkinViewAssets(activePack, auxContext.viewId);
    }
    await initPlayerStoreBridge(role);
    if (!needs || needs.eq) {
      await initEqBridge(role);
    }
    if (needs?.playlists) {
      await usePlaylistStore.getState().loadPlaylists();
    }
    await initSkinBridge(role);

    renderRoot(<SkinModeApp />);
    if (auxContext) {
      emitSkinAuxReady(auxContext.skinId, auxContext.viewId);
    }
    return;
  }

  await bootstrapTheme();
  if (role === "main") showOnboardingSplash();
  await bootstrapVisualizer();
  await bootstrapEqualizer();
  await bootstrapPlaybackSettings();
  await bootstrapSkin();

  await initPlayerStoreBridge(role);
  await initThemeBridge(role);
  await initVisualizerBridge(role);
  await initEqBridge(role);
  await initSkinBridge(role);

  if (isSkinModeWindow()) {
    const { activePack, activeViewId } = useSkinStore.getState();
    if (activePack) {
      await preloadSkinSwitchAssets(activePack, activeViewId);
    }
  }

  const Root = isAnySkinWindow()
    ? SkinModeApp
    : isAppearanceWindow()
      ? AppearanceApp
      : App;

  renderRoot(<Root />);
}

void start();
