import { useCallback, useEffect, useId, useRef, useState } from "react";
import { Trans, useTranslation } from "react-i18next";
import { listen } from "@tauri-apps/api/event";
import {
  describeDevicesCommandError,
  formatDeviceTime,
} from "@/lib/devices/libraryHost";
import { showDeviceHostFailedToast } from "@/lib/devices/deviceToasts";
import {
  getLibraryHostStatus,
  LIBRARY_HOST_DEVICES_EVENT,
  LIBRARY_HOST_STATUS_EVENT,
  listPairedDevices,
  revokePairedDevice,
  setLibraryHostEnabled,
} from "@/lib/tauri";
import type { LibraryHostStatus, PairedDevice } from "@/types/libraryHost";
import { AlertConfirmation } from "@/components/common/AlertConfirmation/AlertConfirmation";
import { Button } from "@/components/common/Button/Button";
import {
  Field,
  FieldContent,
  FieldDescription,
  FieldLabel,
  FormField,
} from "@/components/common/Field/Field";
import { Switch } from "@/components/common/Switch/Switch";
import { IconSmartphone } from "@/components/icons";
import { AddDeviceDialog } from "./AddDeviceDialog";
import { DeviceName } from "./DeviceName";
import { ReconnectDeviceDialog } from "./ReconnectDeviceDialog";
import {
  startConnectedDevices,
  useConnectedDevicesStore,
  useIsDeviceConnected,
} from "@/store/useConnectedDevicesStore";
import "./DevicesSection.css";

/**
 * Preferences → Devices: whether devices on this network may connect to
 * the library, and the paired devices. A host that can't start says why in
 * an error toast.
 *
 * Device names come from the devices; they are only ever rendered as text.
 */
export function DevicesSection() {
  const { t } = useTranslation(["preferences", "common"]);
  const switchId = useId();
  const listHeadingId = useId();
  const [status, setStatus] = useState<LibraryHostStatus | null>(null);
  const [devices, setDevices] = useState<PairedDevice[] | null>(null);
  const [toggling, setToggling] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [revoking, setRevoking] = useState<PairedDevice | null>(null);
  const [adding, setAdding] = useState(false);
  const [reconnecting, setReconnecting] = useState(false);
  const running = status?.running ?? false;
  const starting =
    status != null && status.enabled && !status.running && !status.error;
  const hostKey = running
    ? `${status?.port ?? ""}|${status?.addresses.join(",") ?? ""}`
    : "";

  // A host that can't start says why in a toast, once per new error.
  const toastedHostError = useRef<string | null>(null);
  useEffect(() => {
    const hostError = status?.enabled ? status.error : null;
    const key = hostError ? JSON.stringify(hostError) : null;
    if (hostError && key !== toastedHostError.current) {
      showDeviceHostFailedToast(hostError);
    }
    toastedHostError.current = key;
  }, [status]);

  // The reconnect code is only good while the host runs.
  useEffect(() => {
    if (!running) setReconnecting(false);
  }, [running]);

  const loadDevices = useCallback(async () => {
    try {
      setDevices(await listPairedDevices());
    } catch (err) {
      setError(describeDevicesCommandError(err));
    }
  }, []);

  // A device that leaves has a newer last-seen time: reload the list.
  const connected = useConnectedDevicesStore((state) => state.connected);
  useEffect(() => {
    void startConnectedDevices();
  }, []);
  const wasConnected = useRef(connected);
  useEffect(() => {
    const left = [...wasConnected.current].some((id) => !connected.has(id));
    wasConnected.current = connected;
    if (left) void loadDevices();
  }, [connected, loadDevices]);

  useEffect(() => {
    let active = true;
    void getLibraryHostStatus()
      .then((next) => {
        if (active) setStatus(next);
      })
      .catch((err: unknown) => {
        if (active) setError(describeDevicesCommandError(err));
      });
    void loadDevices();
    const unlisten = listen<LibraryHostStatus>(
      LIBRARY_HOST_STATUS_EVENT,
      (event) => {
        if (!active) return;
        setStatus(event.payload);
        void loadDevices();
      },
    );
    const unlistenDevices = listen(LIBRARY_HOST_DEVICES_EVENT, () => {
      if (active) void loadDevices();
    });
    return () => {
      active = false;
      void unlisten.then((stop) => stop());
      void unlistenDevices.then((stop) => stop());
    };
  }, [loadDevices]);

  const toggle = async (enabled: boolean) => {
    setToggling(true);
    setError(null);
    setStatus((current) => current && { ...current, enabled, error: null });
    try {
      setStatus(await setLibraryHostEnabled(enabled));
    } catch (err) {
      setError(describeDevicesCommandError(err));
      setStatus(await getLibraryHostStatus().catch(() => null));
    } finally {
      setToggling(false);
    }
  };

  const confirmRevoke = async () => {
    if (!revoking) return;
    setError(null);
    try {
      await revokePairedDevice(revoking.id);
      await loadDevices();
    } catch (err) {
      setError(describeDevicesCommandError(err));
      throw err;
    }
  };

  return (
    <div className="devices-section">
      <Field orientation="horizontal">
        <Switch
          id={switchId}
          checked={status?.enabled ?? false}
          disabled={status == null || toggling}
          onChange={(e) => void toggle(e.target.checked)}
        />
        <FieldContent>
          <FieldLabel htmlFor={switchId}>
            {t("preferences:devices.allow")}
          </FieldLabel>
          {/* While the host starts, the description says so in its place. */}
          <FieldDescription aria-live="polite">
            {starting
              ? t("preferences:devices.starting")
              : t("preferences:devices.allowDescription")}
          </FieldDescription>
        </FieldContent>
      </Field>

      <div className="devices-section__add">
        <Button
          variant="secondary"
          disabled={!status?.running}
          onClick={() => {
            setError(null);
            setAdding(true);
          }}
        >
          {t("preferences:devices.addDevice")}
        </Button>
        {running ? (
          <Button variant="secondary" onClick={() => setReconnecting(true)}>
            {t("preferences:devices.reconnectDevice")}
          </Button>
        ) : null}
      </div>

      {devices && devices.length > 0 ? (
        <FormField
          label={t("preferences:devices.paired")}
          labelId={listHeadingId}
        >
          <ul className="devices-section__list" aria-labelledby={listHeadingId}>
            {devices.map((device) => (
              <DeviceRow
                key={device.id}
                device={device}
                onRevoke={() => {
                  setError(null);
                  setRevoking(device);
                }}
              />
            ))}
          </ul>
        </FormField>
      ) : null}

      {error ? (
        <p className="preferences__error" role="alert">
          {error}
        </p>
      ) : null}

      <AddDeviceDialog
        open={adding}
        onClose={() => setAdding(false)}
        onDevicesChanged={() => void loadDevices()}
      />

      <ReconnectDeviceDialog
        open={reconnecting}
        onClose={() => setReconnecting(false)}
        hostKey={hostKey}
      />

      <AlertConfirmation
        open={revoking != null}
        onClose={() => setRevoking(null)}
        title={t("preferences:devices.revokeTitle")}
        confirmLabel={t("preferences:devices.revokeConfirm")}
        onConfirm={confirmRevoke}
      >
        <p>
          <Trans
            t={t}
            i18nKey="preferences:devices.revokeBody"
            components={{
              name: <DeviceName name={revoking?.name ?? ""} truncate />,
            }}
          />
        </p>
      </AlertConfirmation>
    </div>
  );
}

/** One paired device: its name, whether it's connected or when last seen, and Revoke. */
function DeviceRow({
  device,
  onRevoke,
}: {
  device: PairedDevice;
  onRevoke: () => void;
}) {
  const { t } = useTranslation("preferences");
  const connected = useIsDeviceConnected(device.id);
  return (
    <li
      className={`devices-section__item${connected ? " devices-section__item--connected" : ""}`}
    >
      <span className="devices-section__icon" aria-hidden>
        <IconSmartphone />
        {connected ? (
          <span
            className="devices-section__light"
            data-testid="device-connected-light"
          />
        ) : null}
      </span>
      <div className="devices-section__body">
        <span className="devices-section__name" title={device.name}>
          {device.name}
        </span>
        <span className="devices-section__meta">
          {connected
            ? t("preferences:devices.connectedNow")
            : // Pairing is its first contact, so it counts as seen.
              t("preferences:devices.lastSeen", {
                date: formatDeviceTime(
                  device.lastSeenAtMs ?? device.pairedAtMs,
                ),
              })}
        </span>
      </div>
      <Button
        size="sm"
        variant="secondary"
        aria-label={t("preferences:devices.revokeAria", { name: device.name })}
        onClick={onRevoke}
      >
        {t("preferences:devices.revoke")}
      </Button>
    </li>
  );
}
