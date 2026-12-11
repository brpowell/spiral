import { useTranslation } from "react-i18next";
import { IconSmartphone } from "@/components/icons";
import { useIsDeviceConnected } from "@/store/useConnectedDevicesStore";
import { useNavigationStore } from "@/store/useNavigationStore";
import type { PairedDevice } from "@/types/libraryHost";
import { SidebarItem } from "./SidebarItem/SidebarItem";
import "./SidebarDeviceItem.css";

/**
 * A paired device, with a light while it's connected. Opens its page. The
 * device chose its name, so it is only ever rendered as text.
 */
export function SidebarDeviceItem({ device }: { device: PairedDevice }) {
  const { t } = useTranslation("library");
  const connected = useIsDeviceConnected(device.id);
  const deviceId = useNavigationStore((s) => s.deviceId);
  const openDevice = useNavigationStore((s) => s.openDevice);
  return (
    <li>
      <SidebarItem
        icon={
          <span
            className={`sidebar-device__icon${connected ? " sidebar-device__icon--connected" : ""}`}
          >
            <IconSmartphone />
            {connected ? (
              <span
                className="sidebar-device__light"
                role="img"
                aria-label={t("library:device.connected")}
              />
            ) : null}
          </span>
        }
        active={deviceId === device.id}
        title={device.name}
        onClick={() => openDevice(device.id)}
      >
        <bdi>{device.name}</bdi>
      </SidebarItem>
    </li>
  );
}
