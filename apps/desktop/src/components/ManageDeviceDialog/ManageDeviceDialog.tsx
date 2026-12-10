import { useEffect, useId, useMemo, useRef, useState } from "react";
import { Trans, useTranslation } from "react-i18next";
import { AlertConfirmation } from "@/components/common/AlertConfirmation/AlertConfirmation";
import { Button } from "@/components/common/Button/Button";
import {
  Modal,
  ModalBody,
  ModalFooter,
  ModalHeader,
  ModalTitle,
} from "@/components/common/Modal/Modal";
import { DeviceName } from "@/components/DeviceName/DeviceName";
import type { DeviceDownloadsState } from "@/hooks/useDeviceDownloads";
import { useFocusTrap } from "@/hooks/useFocusTrap";
import { describeDevicesCommandError } from "@/lib/devices/libraryHost";
import { deviceStorage } from "@/lib/devices/storage";
import {
  autoDownloadNewTracks,
  editDeviceDownloads,
  revokePairedDevice,
} from "@/lib/tauri";
import { refreshPairedDevices } from "@/store/usePairedDevicesStore";
import type { PairedDevice } from "@/types/libraryHost";
import {
  AutoDownloadField,
  SwitchOffPrompt,
  SwitchOnPrompt,
} from "./AutoDownloadField";
import "./ManageDeviceDialog.css";

/**
 * Manage a paired device, from its page: whether it downloads tracks by
 * itself (if it can store any), and unpairing it. Flipping the switch changes
 * nothing until Save, which asks first. The page closes itself once the
 * device is unpaired, and this dialog with it.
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
  const { t } = useTranslation(["library", "common"]);
  const titleId = useId();
  const dialogRef = useRef<HTMLDivElement>(null);
  /** The switch as the user left it; null until they touch it. */
  const [draft, setDraft] = useState<boolean | null>(null);
  const [prompt, setPrompt] = useState<"on" | "off" | null>(null);
  const [saving, setSaving] = useState(false);
  const [unpairing, setUnpairing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useFocusTrap(dialogRef, open);

  // Opens as the device is, whatever was left unsaved.
  useEffect(() => {
    if (!open) return;
    setDraft(null);
    setPrompt(null);
    setUnpairing(false);
    setError(null);
  }, [open]);

  const summary = downloads.loaded?.summary;
  const storage = useMemo(
    () =>
      downloads.loaded ? deviceStorage(device, downloads.loaded.rows) : null,
    [device, downloads.loaded],
  );
  const auto = draft ?? summary?.auto ?? false;
  const changed = summary != null && auto !== summary.auto;
  const shownError =
    error ?? (device.supportsDownloads ? downloads.error : null);

  // A failure closes the question and shows here.
  const save = async (change: () => Promise<unknown>) => {
    setSaving(true);
    setError(null);
    try {
      await change();
      await downloads.reload();
      onClose();
    } catch (err) {
      setError(describeDevicesCommandError(err));
    } finally {
      setSaving(false);
    }
  };

  // Everything, whatever was left off before.
  const downloadEverything = () =>
    save(() =>
      editDeviceDownloads(device.id, {
        op: "switchOn",
        clearExclusions: true,
      }),
    );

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
        </ModalHeader>
        <ModalBody>
          <div className="manage-device">
            {device.supportsDownloads ? (
              <AutoDownloadField
                checked={auto}
                disabled={summary == null || saving}
                onChange={setDraft}
              />
            ) : null}
            <div>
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
            </div>
            {shownError ? (
              <p className="manage-device__error" role="alert">
                {shownError}
              </p>
            ) : null}
          </div>
        </ModalBody>
        <ModalFooter
          onCancel={onClose}
          cancelLabel={
            device.supportsDownloads ? t("common:cancel") : t("common:close")
          }
        >
          {device.supportsDownloads ? (
            <Button
              variant="primary"
              disabled={!changed}
              isLoading={saving}
              onClick={() => {
                setError(null);
                if (!auto) setPrompt("off");
                // With nothing left to download, there's nothing to ask.
                else if (summary?.switchOn.tracksWithExcluded === 0)
                  void downloadEverything();
                else setPrompt("on");
              }}
            >
              {t("common:save")}
            </Button>
          ) : null}
        </ModalFooter>
      </Modal>

      {summary ? (
        <SwitchOnPrompt
          open={open && prompt === "on"}
          device={device}
          storage={storage}
          bytes={summary.switchOn.bytesWithExcluded}
          onClose={() => setPrompt(null)}
          onEverything={downloadEverything}
          onNotNow={() => save(() => autoDownloadNewTracks(device.id))}
        />
      ) : null}
      <SwitchOffPrompt
        open={open && prompt === "off"}
        device={device}
        onClose={() => setPrompt(null)}
        onConfirm={(keep) =>
          save(() => editDeviceDownloads(device.id, { op: "switchOff", keep }))
        }
      />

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
