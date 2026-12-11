import { useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/common/Button/Button";
import { ContextMenuItem } from "@/components/ContextMenu/ContextMenu";
import { DeviceDownloads } from "@/components/DeviceDownloads/DeviceDownloads";
import { DeviceRender } from "@/components/DeviceRender/DeviceRender";
import { DeviceStorageBar } from "@/components/DeviceStorageBar/DeviceStorageBar";
import { IconRefresh, IconSettings, IconUnlink } from "@/components/icons";
import { ManageDeviceDialog } from "@/components/ManageDeviceDialog/ManageDeviceDialog";
import { MenuButton } from "@/components/MenuButton/MenuButton";
import { UnpairDeviceDialog } from "@/components/UnpairDeviceDialog/UnpairDeviceDialog";
import { useDeviceDownloads } from "@/hooks/useDeviceDownloads";
import { useRelativeDate } from "@/hooks/useRelativeDate";
import { deviceStorage } from "@/lib/devices/storage";
import {
  useDeviceSyncPercent,
  useIsDeviceConnected,
} from "@/store/useConnectedDevicesStore";
import { useNavigationStore } from "@/store/useNavigationStore";
import {
  startPairedDevices,
  usePairedDevicesStore,
} from "@/store/usePairedDevicesStore";
import "./DeviceDetailView.css";

/**
 * A paired device's page, where its relationship with this library is
 * managed: the device, how far along its sync is or when it last synced, its storage, its settings and unpairing it, then its
 * downloads, or a line saying it can't store any. Stays open while
 * the device is disconnected, and closes itself when it is revoked.
 *
 * The device chose its name, so it is only ever rendered as text.
 */
export function DeviceDetailView({ deviceId }: { deviceId: string }) {
  const { t } = useTranslation("library");
  const device = usePairedDevicesStore((s) =>
    s.devices.find((candidate) => candidate.id === deviceId),
  );
  const loaded = usePairedDevicesStore((s) => s.loaded);
  const syncPercent = useDeviceSyncPercent(deviceId);
  const connected = useIsDeviceConnected(deviceId);
  const lastSynced = useRelativeDate(device?.lastSyncedAtMs);
  const downloads = useDeviceDownloads(
    device?.supportsDownloads ? deviceId : null,
  );
  const storage = useMemo(
    () =>
      device && downloads.loaded
        ? deviceStorage(device, downloads.loaded.rows)
        : null,
    [device, downloads.loaded],
  );
  const [managing, setManaging] = useState(false);
  const [unpairing, setUnpairing] = useState(false);
  const closeDevice = useNavigationStore((s) => s.closeDevice);
  const scrollRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    void startPairedDevices();
  }, []);

  useEffect(() => {
    const revoked = loaded && device == null;
    if (revoked) closeDevice();
  }, [loaded, device, closeDevice]);

  if (device == null) return null;

  return (
    <div className="device-detail detail-view">
      <div className="detail-view__body" ref={scrollRef}>
        <div className="detail-view__chrome">
          <section className="device-detail__hero">
            <div className="device-detail__tile" aria-hidden>
              <DeviceRender
                shape={device.shape}
                syncPercent={syncPercent}
                connected={connected}
              />
            </div>
            <div className="device-detail__meta">
              <h1 className="device-detail__title">
                <bdi>{device.name}</bdi>
              </h1>
              <p className="device-detail__stats">
                {syncPercent != null ? (
                  <>
                    <IconRefresh
                      className="device-detail__syncing-icon"
                      aria-hidden
                    />
                    {t("library:device.syncing", { percent: syncPercent })}
                  </>
                ) : lastSynced != null ? (
                  t("library:device.lastSynced", {
                    date: lastSynced,
                  })
                ) : (
                  t("library:device.neverSynced")
                )}
              </p>
              {storage ? (
                <DeviceStorageBar
                  className="device-detail__storage"
                  storage={storage}
                />
              ) : null}
              <div className="detail-view__actions">
                {device.supportsDownloads ? (
                  <Button
                    variant="secondary"
                    size="sm"
                    onClick={() => setManaging(true)}
                  >
                    <IconSettings />
                    {t("library:device.manage.button")}
                  </Button>
                ) : null}
                <MenuButton
                  triggerPlacement="below-start"
                  ariaLabel={t("library:device.manage.more")}
                  size="sm"
                  variant="secondary"
                >
                  {(close) => (
                    <ContextMenuItem
                      icon={<IconUnlink />}
                      label={t("library:device.manage.unpair")}
                      className="context-menu__danger"
                      onClick={() => {
                        close();
                        setUnpairing(true);
                      }}
                    />
                  )}
                </MenuButton>
              </div>
            </div>
          </section>
        </div>
        {device.supportsDownloads ? (
          <DeviceDownloads
            device={device}
            downloads={downloads}
            scrollRef={scrollRef}
          />
        ) : (
          <p className="device-detail__unsupported">
            {/* Until it first syncs, it hasn't said whether it can. */}
            {device.lastSyncedAtMs == null
              ? t("library:device.downloads.waiting", { name: device.name })
              : t("library:device.downloads.unsupported")}
          </p>
        )}
      </div>
      <ManageDeviceDialog
        open={managing && device.supportsDownloads}
        onClose={() => setManaging(false)}
        device={device}
        downloads={downloads}
      />
      <UnpairDeviceDialog
        open={unpairing}
        onClose={() => setUnpairing(false)}
        device={device}
      />
    </div>
  );
}
