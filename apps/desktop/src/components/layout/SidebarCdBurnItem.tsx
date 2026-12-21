import { SidebarItem } from "./SidebarItem/SidebarItem";
import { ImportIndicator } from "@/components/import/ImportIndicator/ImportIndicator";
import { t } from "@/lib/i18n/i18n";
import { useNavigationStore } from "@/store/useNavigationStore";

/** The running burn. Its drive leaves the sidebar while Spiral has it to itself. */
export function SidebarCdBurnItem() {
  const active = useNavigationStore((s) => s.cdBurnOpen);
  const openCdBurn = useNavigationStore((s) => s.openCdBurn);
  return (
    <li>
      <SidebarItem
        icon={<ImportIndicator inline />}
        active={active}
        onClick={openCdBurn}
      >
        {t("library:cd.burn.burning")}
      </SidebarItem>
    </li>
  );
}
