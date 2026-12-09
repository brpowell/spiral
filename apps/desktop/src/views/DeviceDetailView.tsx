import { useEffect, useRef } from "react";
import { useTranslation } from "react-i18next";
import { DeviceDownloads } from "@/components/DeviceDownloads/DeviceDownloads";
import { IconSmartphone } from "@/components/icons";
import { formatDeviceTime } from "@/lib/devices/libraryHost";
import { useIsDeviceConnected } from "@/store/useConnectedDevicesStore";
import { useNavigationStore } from "@/store/useNavigationStore";
import {
  startPairedDevices,
  usePairedDevicesStore,
} from "@/store/usePairedDevicesStore";
import "./DeviceDetailView.css";

/**
 * A paired device's page, where its relationship with this library is
 * managed: the device, whether it's connected and when it last synced, then
 * its downloads, or a line saying it can't store any. Closes itself when the
 * device is revoked.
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
  const closeDevice = useNavigationStore((s) => s.closeDevice);
  const scrollRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    void startPairedDevices();
  }, []);

  useEffect(() => {
    if (loaded && device == null) closeDevice();
  }, [loaded, device, closeDevice]);

  if (device == null) return null;

  // Pairing is its first contact, so it counts as seen.
  const lastSeenAtMs = device.lastSeenAtMs ?? device.pairedAtMs;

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
              <p className="device-detail__status">
                {connected ? (
                  <span className="device-detail__light" aria-hidden />
                ) : null}
                {connected
                  ? t("library:device.connected")
                  : t("library:device.lastSeen", {
                      date: formatDeviceTime(lastSeenAtMs),
                    })}
              </p>
              <p className="device-detail__stats">
                {device.lastSyncedAtMs != null
                  ? t("library:device.lastSynced", {
                      date: formatDeviceTime(device.lastSyncedAtMs),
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
