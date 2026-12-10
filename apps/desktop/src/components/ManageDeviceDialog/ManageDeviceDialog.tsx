import { useEffect, useId, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/common/Button/Button";
import {
  Modal,
  ModalBody,
  ModalFooter,
  ModalHeader,
  ModalTitle,
} from "@/components/common/Modal/Modal";
import type { DeviceDownloadsState } from "@/hooks/useDeviceDownloads";
import { useFocusTrap } from "@/hooks/useFocusTrap";
import { describeDevicesCommandError } from "@/lib/devices/libraryHost";
import { deviceStorage } from "@/lib/devices/storage";
import { autoDownloadNewTracks, editDeviceDownloads } from "@/lib/tauri";
import type { PairedDevice } from "@/types/libraryHost";
import { AutoDownloadField, SwitchOnPrompt } from "./AutoDownloadField";
import "./ManageDeviceDialog.css";

/**
 * A paired device's settings, from its page: whether it downloads tracks by
 * itself. Flipping the switch changes nothing until Save, which asks first
 * when switching on.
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
  const [asking, setAsking] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useFocusTrap(dialogRef, open);

  // Opens as the device is, whatever was left unsaved.
  useEffect(() => {
    if (!open) return;
    setDraft(null);
    setAsking(false);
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
  const shownError = error ?? downloads.error;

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

  // Everything, tracks removed earlier too.
  const downloadEverything = () =>
    save(() => editDeviceDownloads(device.id, { op: "downloadEverything" }));

  // What's already on the device stays.
  const switchOff = () =>
    save(() => editDeviceDownloads(device.id, { op: "switchOff" }));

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
            <AutoDownloadField
              checked={auto}
              disabled={summary == null || saving}
              onChange={setDraft}
            />
            {shownError ? (
              <p className="manage-device__error" role="alert">
                {shownError}
              </p>
            ) : null}
          </div>
        </ModalBody>
        <ModalFooter onCancel={onClose} cancelLabel={t("common:cancel")}>
          <Button
            variant="primary"
            disabled={!changed}
            isLoading={saving}
            onClick={() => {
              setError(null);
              if (!auto) void switchOff();
              // With nothing left to download, there's nothing to ask.
              else if (summary?.switchOn.tracks === 0)
                void downloadEverything();
              else setAsking(true);
            }}
          >
            {t("common:save")}
          </Button>
        </ModalFooter>
      </Modal>

      {summary ? (
        <SwitchOnPrompt
          open={open && asking}
          device={device}
          storage={storage}
          bytes={summary.switchOn.bytes}
          onClose={() => setAsking(false)}
          onEverything={downloadEverything}
          onNotNow={() => save(() => autoDownloadNewTracks(device.id))}
        />
      ) : null}
    </>
  );
}
