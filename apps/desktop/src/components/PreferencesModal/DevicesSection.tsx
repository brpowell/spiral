import { useCallback, useEffect, useId, useState } from "react";
import { Trans, useTranslation } from "react-i18next";
import { listen } from "@tauri-apps/api/event";
import {
  describeDevicesCommandError,
  describeLibraryHostError,
  formatDeviceTime,
} from "@/lib/devices/libraryHost";
import {
  getLibraryHostStatus,
  LIBRARY_HOST_DEVICES_EVENT,
  LIBRARY_HOST_STATUS_EVENT,
  listPairedDevices,
  revokePairedDevice,
  setLibraryHostEnabled,
} from "@/lib/tauri";
import type { LibraryHostStatus, PairedDevice } from "@/types/libraryHost";
import { Alert } from "@/components/common/Alert/Alert";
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
import { IconSmartphone, IconWarning } from "@/components/icons";
import { AddDeviceDialog } from "./AddDeviceDialog";
import { DeviceName } from "./DeviceName";
import { ReconnectDeviceDialog } from "./ReconnectDeviceDialog";
import "./DevicesSection.css";

/**
 * Preferences → Devices: whether devices on this network may connect to
 * the library, how the host is doing, and the paired devices.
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
  const hostKey = running
    ? `${status?.port ?? ""}|${status?.addresses.join(",") ?? ""}`
    : "";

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
          <FieldDescription>
            {t("preferences:devices.allowDescription")}
          </FieldDescription>
        </FieldContent>
      </Field>

      {status ? <HostStatusView status={status} /> : null}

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
        {running ? null : (
          <span className="preferences__hint">
            {t("preferences:devices.addDeviceHint")}
          </span>
        )}
      </div>

      <FormField
        label={t("preferences:devices.paired")}
        labelId={listHeadingId}
      >
        {devices && devices.length > 0 ? (
          <ul className="devices-section__list" aria-labelledby={listHeadingId}>
            {devices.map((device) => (
              <li key={device.id} className="devices-section__item">
                <span className="devices-section__icon" aria-hidden>
                  <IconSmartphone />
                </span>
                <div className="devices-section__body">
                  <span className="devices-section__name" title={device.name}>
                    {device.name}
                  </span>
                  <span className="devices-section__meta">
                    {t("preferences:devices.pairedAt", {
                      date: formatDeviceTime(device.pairedAtMs),
                    })}
                    {" · "}
                    {device.lastSeenAtMs == null
                      ? t("preferences:devices.neverSeen")
                      : t("preferences:devices.lastSeen", {
                          date: formatDeviceTime(device.lastSeenAtMs),
                        })}
                  </span>
                </div>
                <Button
                  size="sm"
                  variant="secondary"
                  aria-label={t("preferences:devices.revokeAria", {
                    name: device.name,
                  })}
                  onClick={() => {
                    setError(null);
                    setRevoking(device);
                  }}
                >
                  {t("preferences:devices.revoke")}
                </Button>
              </li>
            ))}
          </ul>
        ) : devices ? (
          <p className="preferences__hint">{t("preferences:devices.none")}</p>
        ) : null}
      </FormField>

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

function HostStatusView({ status }: { status: LibraryHostStatus }) {
  const { t } = useTranslation("preferences");
  if (status.running) {
    return (
      <div className="devices-section__status" role="status">
        <p className="devices-section__state devices-section__state--on">
          {t("preferences:devices.running", { port: status.port })}
        </p>
        {status.addresses.length > 0 ? (
          <p className="preferences__hint">
            {t("preferences:devices.listeningOn")}{" "}
            {status.addresses.map((address, i) => (
              <span key={address}>
                {i > 0 ? ", " : null}
                <code>{address}</code>
              </span>
            ))}
          </p>
        ) : (
          <p className="preferences__hint">
            {t("preferences:devices.noAddresses")}
          </p>
        )}
      </div>
    );
  }
  if (status.enabled && status.error) {
    return (
      <Alert variant="error" icon={<IconWarning />}>
        <strong>{t("preferences:devices.notRunning")}</strong>{" "}
        {describeLibraryHostError(status.error)}
      </Alert>
    );
  }
  return (
    <p className="preferences__hint" role="status">
      {status.enabled
        ? t("preferences:devices.starting")
        : t("preferences:devices.off")}
    </p>
  );
}
