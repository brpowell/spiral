import { SidebarItem } from "./SidebarItem/SidebarItem";
import { ImportIndicator } from "@/components/import/ImportIndicator/ImportIndicator";
import { t } from "@/lib/i18n/i18n";
import { useCdBurnStore } from "@/store/useCdBurnStore";
import { useNavigationStore } from "@/store/useNavigationStore";
import "./SidebarCdDriveItem.css";

/** Stands in for the drive while it burns: its disc can't be read meanwhile. */
export function SidebarCdBurnItem() {
  const driveId = useCdBurnStore((s) => s.burn?.driveId ?? null);
  const show = useCdBurnStore((s) => s.show);
  const active = useNavigationStore(
    (s) => driveId != null && s.cdDriveId === driveId,
  );
  return (
    <li className="sidebar-cd-burn-item">
      <SidebarItem
        icon={<ImportIndicator inline />}
        active={active}
        onClick={show}
      >
        {t("library:cd.burn.burning")}
      </SidebarItem>
    </li>
  );
}
