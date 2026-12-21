import type { ReactNode } from "react";
import { DragDropProvider } from "@dnd-kit/react";
import { move } from "@dnd-kit/helpers";
import { useTranslation } from "react-i18next";
import { isCdSidebarDiscReady } from "@/lib/cd/cdTracks";
import {
  CLICKABLE_ITEM_POINTER_SENSOR,
  SORT_KEYBOARD_SENSOR,
} from "@/lib/ui/dndSortSensors";
import { type NavView, useNavigationStore } from "@/store/useNavigationStore";
import { usePlaylistStore } from "@/store/usePlaylistStore";
import { useCdStore } from "@/store/useCdStore";
import { useDevicesAvailable } from "@/store/useDevicesAvailableStore";
import { usePairedDevices } from "@/hooks/usePairedDevices";
import { useContextMenu } from "@/hooks/useContextMenu";
import {
  ContextMenu,
  ContextMenuItem,
} from "@/components/ContextMenu/ContextMenu";
import {
  IconAlbums,
  IconArtists,
  IconGenres,
  IconTracks,
  IconPlaylistAdd,
} from "@/components/icons";
import {
  SidebarFooter,
  SidebarFrame,
  SidebarList,
  SidebarSection,
} from "./SidebarChrome";
import { SidebarItem } from "./SidebarItem/SidebarItem";
import { SidebarMoreMenu } from "./SidebarMoreMenu";
import { SidebarPlaylistItem } from "./SidebarPlaylistItem";
import { SidebarStudioItem } from "./SidebarStudioItem";
import { SidebarCdBurnItem } from "./SidebarCdBurnItem";
import { isBurnActive, useCdBurnStore } from "@/store/useCdBurnStore";
import { SidebarCdDriveItem } from "./SidebarCdDriveItem";
import { SidebarDeviceItem } from "./SidebarDeviceItem";
import "./Sidebar.css";

/** Allow drag from the inner button while sorting the whole <li>. */
const PLAYLIST_SORT_SENSORS = [
  CLICKABLE_ITEM_POINTER_SENSOR,
  SORT_KEYBOARD_SENSOR,
];

const NAV_ITEMS: {
  view: NavView;
  labelKey:
    | "views.tracks.title"
    | "views.albums.title"
    | "views.artists.title"
    | "views.genres.title";
  icon: ReactNode;
  enabled: boolean;
}[] = [
  {
    view: "library",
    labelKey: "views.tracks.title",
    icon: <IconTracks />,
    enabled: true,
  },
  {
    view: "albums",
    labelKey: "views.albums.title",
    icon: <IconAlbums />,
    enabled: true,
  },
  {
    view: "artists",
    labelKey: "views.artists.title",
    icon: <IconArtists />,
    enabled: true,
  },
  {
    view: "genres",
    labelKey: "views.genres.title",
    icon: <IconGenres />,
    enabled: true,
  },
];

/** Main-window library navigation rail. */
export function Sidebar() {
  const { t } = useTranslation(["common", "library"]);
  const view = useNavigationStore((s) => s.view);
  const playlistId = useNavigationStore((s) => s.playlistId);
  const cdDriveId = useNavigationStore((s) => s.cdDriveId);
  const deviceId = useNavigationStore((s) => s.deviceId);
  const burningDriveId = useCdBurnStore((s) =>
    isBurnActive(s.burn) ? (s.burn?.driveId ?? null) : null,
  );
  const isBurning = burningDriveId != null;
  const setView = useNavigationStore((s) => s.setView);
  const playlists = usePlaylistStore((s) => s.playlists);
  const reorderPlaylists = usePlaylistStore((s) => s.reorderPlaylists);
  const cdDrives = useCdStore((s) => s.drives);
  const discsByDriveId = useCdStore((s) => s.discsByDriveId);
  const cdtextAttemptedDriveIds = useCdStore((s) => s.cdtextAttemptedDriveIds);
  const readyCdDrives = cdDrives.filter(
    (drive) =>
      drive.id !== burningDriveId &&
      isCdSidebarDiscReady(
        discsByDriveId[drive.id],
        cdtextAttemptedDriveIds.has(drive.id),
      ),
  );
  const pairedDevices = usePairedDevices(useDevicesAvailable());
  const openPlaylistEditor = usePlaylistStore((s) => s.openPlaylistEditor);
  const playlistsMenu = useContextMenu();

  return (
    <SidebarFrame
      className="sidebar--library"
      aria-label={t("common:sidebar.navAria")}
    >
      <div className="sidebar__scroll">
        <SidebarList>
          {NAV_ITEMS.map((item) => {
            const isActive =
              item.view === view &&
              playlistId == null &&
              cdDriveId == null &&
              deviceId == null;
            return (
              <li key={item.view}>
                <SidebarItem
                  icon={item.icon}
                  active={isActive}
                  disabled={!item.enabled}
                  onClick={() => item.enabled && setView(item.view)}
                >
                  {t(item.labelKey, { ns: "library" })}
                </SidebarItem>
              </li>
            );
          })}
          <li>
            <SidebarStudioItem />
          </li>
        </SidebarList>

        {readyCdDrives.length > 0 || pairedDevices.length > 0 || isBurning ? (
          <SidebarSection label={t("library:views.devices.title")}>
            <ul className="sidebar__device-list">
              {isBurning ? <SidebarCdBurnItem /> : null}
              {readyCdDrives.map((drive) => (
                <SidebarCdDriveItem key={drive.id} drive={drive} />
              ))}
              {pairedDevices.map((device) => (
                <SidebarDeviceItem key={device.id} device={device} />
              ))}
            </ul>
          </SidebarSection>
        ) : null}

        <SidebarSection
          label={t("library:views.playlists.title")}
          grow
          onContextMenu={playlistsMenu.onContextMenu}
        >
          {playlists.length === 0 ? (
            <p className="sidebar__playlists-empty">
              {t("common:sidebar.playlistsEmpty")}
            </p>
          ) : (
            <DragDropProvider
              sensors={PLAYLIST_SORT_SENSORS}
              onDragEnd={(event) => {
                if (event.canceled) return;
                const next = move(playlists, event);
                const unchanged = next.every(
                  (playlist, index) => playlist.id === playlists[index]?.id,
                );
                if (unchanged) return;
                void reorderPlaylists(next.map((playlist) => playlist.id));
              }}
            >
              <ul className="sidebar__playlist-list">
                {playlists.map((playlist, index) => (
                  <SidebarPlaylistItem
                    key={playlist.id}
                    playlist={playlist}
                    index={index}
                  />
                ))}
              </ul>
            </DragDropProvider>
          )}
        </SidebarSection>
      </div>

      <SidebarFooter>
        <SidebarMoreMenu />
      </SidebarFooter>

      <ContextMenu
        open={playlistsMenu.open}
        anchor={playlistsMenu.anchor}
        position={playlistsMenu.position}
        menuRef={playlistsMenu.menuRef}
      >
        <ContextMenuItem
          icon={<IconPlaylistAdd />}
          label={t("library:actions.newPlaylist")}
          onClick={() => {
            playlistsMenu.closeMenu();
            openPlaylistEditor("new");
          }}
        />
      </ContextMenu>
    </SidebarFrame>
  );
}
