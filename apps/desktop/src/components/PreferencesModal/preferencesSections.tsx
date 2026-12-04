import type { ReactNode } from "react";
import { t } from "@/lib/i18n/i18n";
import {
  IconAudioWaveform,
  IconDisc,
  IconGlasses,
  IconInfo,
  IconOpenFolder,
  IconPalette,
  IconRefresh,
  IconSmartphone,
} from "@/components/icons";

export type PreferencesSectionId =
  | "library"
  | "cd"
  | "playback"
  | "listening"
  | "devices"
  | "metadata"
  | "studio"
  | "updates";

export interface PreferencesSectionConfig {
  id: PreferencesSectionId;
  label: string;
  icon: ReactNode;
}

export const PREFERENCES_SECTIONS: PreferencesSectionConfig[] = [
  {
    id: "library",
    label: t("preferences:sections.library"),
    icon: <IconOpenFolder />,
  },
  {
    id: "cd",
    label: t("preferences:sections.cd"),
    icon: <IconDisc />,
  },
  {
    id: "playback",
    label: t("preferences:sections.playback"),
    icon: <IconAudioWaveform />,
  },
  {
    id: "listening",
    label: t("preferences:sections.listening"),
    icon: <IconGlasses />,
  },
  {
    id: "devices",
    label: t("preferences:sections.devices"),
    icon: <IconSmartphone />,
  },
  {
    id: "metadata",
    label: t("preferences:sections.metadata"),
    icon: <IconInfo />,
  },
  {
    id: "studio",
    label: t("preferences:sections.studio"),
    icon: <IconPalette />,
  },
  {
    id: "updates",
    label: t("preferences:sections.updates"),
    icon: <IconRefresh />,
  },
];

/**
 * The sections to list. Devices only when the build ships it: the backend
 * decides (see `useDevicesAvailable`).
 */
export function visiblePreferencesSections(
  devicesAvailable: boolean,
): PreferencesSectionConfig[] {
  return devicesAvailable
    ? PREFERENCES_SECTIONS
    : PREFERENCES_SECTIONS.filter((section) => section.id !== "devices");
}
