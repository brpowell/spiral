import { useEffect, useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { listen } from "@tauri-apps/api/event";
import { describeDevicesCommandError } from "@/lib/devices/libraryHost";
import { showDeviceHostFailedToast } from "@/lib/devices/deviceToasts";
import {
  getLibraryHostStatus,
  LIBRARY_HOST_STATUS_EVENT,
  setLibraryHostEnabled,
} from "@/lib/tauri";
import type { LibraryHostStatus } from "@/types/libraryHost";
import { Button } from "@/components/common/Button/Button";
import {
  Field,
  FieldContent,
  FieldDescription,
  FieldLabel,
} from "@/components/common/Field/Field";
import { Switch } from "@/components/common/Switch/Switch";
import { openConnectDevice } from "@/store/useConnectDeviceStore";
import "./DevicesSection.css";

/**
 * Preferences → Devices: whether devices on this network may connect to
 * the library, and a way to connect one. Paired devices are managed from
 * their own pages. A host that can't start says why in an error toast.
 */
export function DevicesSection() {
  const { t } = useTranslation(["preferences", "common"]);
  const switchId = useId();
  const [status, setStatus] = useState<LibraryHostStatus | null>(null);
  const [toggling, setToggling] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const running = status?.running ?? false;
  const starting =
    status != null && status.enabled && !status.running && !status.error;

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

  useEffect(() => {
    let active = true;
    void getLibraryHostStatus()
      .then((next) => {
        if (active) setStatus(next);
      })
      .catch((err: unknown) => {
        if (active) setError(describeDevicesCommandError(err));
      });
    const unlisten = listen<LibraryHostStatus>(
      LIBRARY_HOST_STATUS_EVENT,
      (event) => {
        if (active) setStatus(event.payload);
      },
    );
    return () => {
      active = false;
      void unlisten.then((stop) => stop());
    };
  }, []);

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

      <div className="devices-section__connect">
        <Button
          variant="secondary"
          disabled={!running}
          onClick={() => {
            setError(null);
            openConnectDevice();
          }}
        >
          {t("preferences:devices.connectDevice")}
        </Button>
      </div>

      {error ? (
        <p className="preferences__error" role="alert">
          {error}
        </p>
      ) : null}
    </div>
  );
}
