import { useEffect, useState } from "react";
import { Trans, useTranslation } from "react-i18next";
import { AlertConfirmation } from "@/components/common/AlertConfirmation/AlertConfirmation";
import { DeviceName } from "@/components/DeviceName/DeviceName";
import { describeDevicesCommandError } from "@/lib/devices/libraryHost";
import { revokePairedDevice } from "@/lib/tauri";
import { refreshPairedDevices } from "@/store/usePairedDevicesStore";
import type { PairedDevice } from "@/types/libraryHost";
import "./UnpairDeviceDialog.css";

/** Asks before unpairing a device. Stays open to say why if that fails. */
export function UnpairDeviceDialog({
  open,
  onClose,
  device,
}: {
  open: boolean;
  onClose: () => void;
  device: PairedDevice;
}) {
  const { t } = useTranslation("library");
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (open) setError(null);
  }, [open]);

  const unpair = async () => {
    setError(null);
    try {
      await revokePairedDevice(device.id);
    } catch (err) {
      setError(describeDevicesCommandError(err));
      throw err;
    }
    await refreshPairedDevices();
  };

  return (
    <AlertConfirmation
      open={open}
      onClose={onClose}
      title={t("library:device.unpair.title")}
      confirmLabel={t("library:device.unpair.confirm")}
      onConfirm={unpair}
    >
      <p>
        <Trans
          t={t}
          i18nKey="library:device.unpair.body"
          components={{ name: <DeviceName name={device.name} truncate /> }}
        />
      </p>
      {error ? (
        <p className="unpair-device__error" role="alert">
          {error}
        </p>
      ) : null}
    </AlertConfirmation>
  );
}
