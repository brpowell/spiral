import { IconSmartphone } from "@/components/icons";
import { useNavigationStore } from "@/store/useNavigationStore";
import type { PairedDevice } from "@/types/libraryHost";
import { SidebarItem } from "./SidebarItem/SidebarItem";

/**
 * A paired device connected to the library right now. Opens its page. The
 * device chose its name, so it is only ever rendered as text.
 */
export function SidebarDeviceItem({ device }: { device: PairedDevice }) {
  const deviceId = useNavigationStore((s) => s.deviceId);
  const openDevice = useNavigationStore((s) => s.openDevice);
  return (
    <li>
      <SidebarItem
        icon={<IconSmartphone />}
        active={deviceId === device.id}
        title={device.name}
        onClick={() => openDevice(device.id)}
      >
        <bdi>{device.name}</bdi>
      </SidebarItem>
    </li>
  );
}
