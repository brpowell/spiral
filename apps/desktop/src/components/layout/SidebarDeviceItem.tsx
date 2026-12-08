import { useTranslation } from "react-i18next";
import { IconSmartphone } from "@/components/icons";
import { useLibrarySettingsStore } from "@/store/useLibrarySettingsStore";
import type { PairedDevice } from "@/types/libraryHost";
import { SidebarItem } from "./SidebarItem/SidebarItem";
import "./SidebarDeviceItem.css";

/**
 * A paired device connected to the library right now. Opens Preferences ›
 * Devices. The device chose its name, so it is only ever rendered as text.
 */
export function SidebarDeviceItem({ device }: { device: PairedDevice }) {
  const { t } = useTranslation("common");
  const openPreferences = useLibrarySettingsStore((s) => s.openPreferences);
  return (
    <li className="sidebar-device-item">
      <SidebarItem
        icon={
          <>
            <IconSmartphone />
            <span className="sidebar-device-item__light" aria-hidden />
          </>
        }
        title={device.name}
        aria-label={t("common:sidebar.connectedDeviceAria", {
          name: device.name,
        })}
        onClick={() => openPreferences("devices")}
      >
        <bdi>{device.name}</bdi>
      </SidebarItem>
    </li>
  );
}
