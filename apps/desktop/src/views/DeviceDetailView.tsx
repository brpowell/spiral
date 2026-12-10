import { useEffect, useRef } from "react";
import { useTranslation } from "react-i18next";
import { DeviceDownloads } from "@/components/DeviceDownloads/DeviceDownloads";
import { IconSmartphone } from "@/components/icons";
import { useRelativeDate } from "@/hooks/useRelativeDate";
import {
  useConnectedDevicesStore,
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
 * managed: the device and when it last synced, then its downloads, or a line
 * saying it can't store any. Closes itself when the device disconnects or is
 * revoked.
 *
 * The device chose its name, so it is only ever rendered as text.
 */
export function DeviceDetailView({ deviceId }: { deviceId: string }) {
  const { t } = useTranslation("library");
  const device = usePairedDevicesStore((s) =>
    s.devices.find((candidate) => candidate.id === deviceId),
  );
  const loaded = usePairedDevicesStore((s) => s.loaded);
  const connected = useIsDeviceConnected(deviceId);
  const presenceLoaded = useConnectedDevicesStore((s) => s.loaded);
  const lastSynced = useRelativeDate(device?.lastSyncedAtMs);
  const closeDevice = useNavigationStore((s) => s.closeDevice);
  const scrollRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    void startPairedDevices();
  }, []);

  useEffect(() => {
    const revoked = loaded && device == null;
    const disconnected = presenceLoaded && !connected;
    if (revoked || disconnected) closeDevice();
  }, [loaded, device, presenceLoaded, connected, closeDevice]);

  if (device == null) return null;

  return (
    <div className="device-detail detail-view">
      <div className="detail-view__body" ref={scrollRef}>
        <div className="detail-view__chrome">
          <section className="device-detail__hero">
            <div className="device-detail__tile" aria-hidden>
              <IconSmartphone />
            </div>
            <div className="device-detail__meta">
              <h1 className="device-detail__title">
                <bdi>{device.name}</bdi>
              </h1>
              <p className="device-detail__stats">
                {lastSynced != null
                  ? t("library:device.lastSynced", {
                      date: lastSynced,
                    })
                  : t("library:device.neverSynced")}
              </p>
            </div>
          </section>
        </div>
        {device.supportsDownloads ? (
          <DeviceDownloads device={device} scrollRef={scrollRef} />
        ) : (
          <p className="device-detail__unsupported">
            {/* Until it first syncs, it hasn't said whether it can. */}
            {device.lastSyncedAtMs == null
              ? t("library:device.downloads.waiting", { name: device.name })
              : t("library:device.downloads.unsupported")}
          </p>
        )}
      </div>
    </div>
  );
}
