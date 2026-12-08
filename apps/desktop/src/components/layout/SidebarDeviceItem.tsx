import { useTranslation } from "react-i18next";
import {
  StatusIndicator,
  StatusIndicatorAnchor,
} from "@/components/common/StatusIndicator/StatusIndicator";
import { IconSmartphone } from "@/components/icons";
import { useNavigationStore } from "@/store/useNavigationStore";
import type { PairedDevice } from "@/types/libraryHost";
import { SidebarItem } from "./SidebarItem/SidebarItem";
import "./SidebarDeviceItem.css";

/**
 * A paired device connected to the library right now. Opens its page. The
 * device chose its name, so it is only ever rendered as text.
 */
export function SidebarDeviceItem({ device }: { device: PairedDevice }) {
  const { t } = useTranslation("common");
  const deviceId = useNavigationStore((s) => s.deviceId);
  const openDevice = useNavigationStore((s) => s.openDevice);
  return (
    <li>
      <SidebarItem
        leading={
          <StatusIndicatorAnchor className="sidebar-item__icon">
            <IconSmartphone />
            <StatusIndicator className="sidebar-device-item__light" />
          </StatusIndicatorAnchor>
        }
        active={deviceId === device.id}
        title={device.name}
        aria-label={t("common:sidebar.connectedDeviceAria", {
          name: device.name,
        })}
        onClick={() => openDevice(device.id)}
      >
        <bdi>{device.name}</bdi>
      </SidebarItem>
    </li>
  );
}
