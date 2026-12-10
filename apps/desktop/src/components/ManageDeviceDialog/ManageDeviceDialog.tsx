import { useId, useRef, useState } from "react";
import { Trans, useTranslation } from "react-i18next";
import { AlertConfirmation } from "@/components/common/AlertConfirmation/AlertConfirmation";
import { Button } from "@/components/common/Button/Button";
import {
  Modal,
  ModalBody,
  ModalCloseButton,
  ModalHeader,
  ModalTitle,
} from "@/components/common/Modal/Modal";
import { DeviceName } from "@/components/DeviceName/DeviceName";
import type { DeviceDownloadsState } from "@/hooks/useDeviceDownloads";
import { useFocusTrap } from "@/hooks/useFocusTrap";
import { describeDevicesCommandError } from "@/lib/devices/libraryHost";
import { revokePairedDevice } from "@/lib/tauri";
import { refreshPairedDevices } from "@/store/usePairedDevicesStore";
import type { PairedDevice } from "@/types/libraryHost";
import { AutoDownloadField } from "./AutoDownloadField";
import "./ManageDeviceDialog.css";

/**
 * Manage a paired device, from its page: whether it downloads the whole
 * library (if it can store any), and unpairing it. The page closes itself
 * once the device is unpaired, and this dialog with it.
 */
export function ManageDeviceDialog({
  open,
  onClose,
  device,
  downloads,
}: {
  open: boolean;
  onClose: () => void;
  device: PairedDevice;
  downloads: DeviceDownloadsState;
}) {
  const { t } = useTranslation("library");
  const titleId = useId();
  const dialogRef = useRef<HTMLDivElement>(null);
  const [unpairing, setUnpairing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useFocusTrap(dialogRef, open);

  // A failure closes the question and shows here, under the button.
  const unpair = async () => {
    try {
      await revokePairedDevice(device.id);
      await refreshPairedDevices();
    } catch (err) {
      setError(describeDevicesCommandError(err));
    }
  };

  return (
    <>
      <Modal
        open={open}
        onClose={onClose}
        size="sm"
        panelRef={dialogRef}
        labelledBy={titleId}
      >
        <ModalHeader>
          <ModalTitle id={titleId}>
            {t("library:device.manage.title")}
          </ModalTitle>
          <ModalCloseButton onClick={onClose} />
        </ModalHeader>
        <ModalBody>
          <div className="manage-device">
            {device.supportsDownloads ? (
              <AutoDownloadField device={device} downloads={downloads} />
            ) : null}
            <div className="manage-device__unpair">
              <Button
                variant="danger"
                size="sm"
                onClick={() => {
                  setError(null);
                  setUnpairing(true);
                }}
              >
                {t("library:device.manage.unpair")}
              </Button>
              {error ? (
                <p className="manage-device__error" role="alert">
                  {error}
                </p>
              ) : null}
            </div>
          </div>
        </ModalBody>
      </Modal>

      <AlertConfirmation
        open={open && unpairing}
        onClose={() => setUnpairing(false)}
        title={t("library:device.manage.unpairTitle")}
        confirmLabel={t("library:device.manage.unpairConfirm")}
        onConfirm={unpair}
      >
        <p>
          <Trans
            t={t}
            i18nKey="library:device.manage.unpairBody"
            components={{ name: <DeviceName name={device.name} truncate /> }}
          />
        </p>
      </AlertConfirmation>
    </>
  );
}
