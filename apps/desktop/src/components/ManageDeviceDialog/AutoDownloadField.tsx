import { useId } from "react";
import { useTranslation } from "react-i18next";
import { AlertConfirmation } from "@/components/common/AlertConfirmation/AlertConfirmation";
import {
  Field,
  FieldContent,
  FieldDescription,
  FieldLabel,
} from "@/components/common/Field/Field";
import { Switch } from "@/components/common/Switch/Switch";
import { DeviceStorageBar } from "@/components/DeviceStorageBar/DeviceStorageBar";
import type { DeviceStorage } from "@/lib/devices/storage";
import type { PairedDevice } from "@/types/libraryHost";
import "./AutoDownloadField.css";

/** "Automatically download tracks": the switch and what it does. */
export function AutoDownloadField({
  checked,
  disabled,
  onChange,
}: {
  checked: boolean;
  disabled: boolean;
  onChange: (checked: boolean) => void;
}) {
  const { t } = useTranslation("library");
  const switchId = useId();
  return (
    <Field orientation="horizontal">
      <Switch
        id={switchId}
        checked={checked}
        disabled={disabled}
        onChange={(e) => onChange(e.target.checked)}
      />
      <FieldContent>
        <FieldLabel htmlFor={switchId}>
          {t("library:device.downloads.auto")}
        </FieldLabel>
        <FieldDescription>
          {t("library:device.downloads.autoDescription")}
        </FieldDescription>
      </FieldContent>
    </Field>
  );
}

/** Saving the switch off: whether the tracks already there stay. */
export function SwitchOffPrompt({
  open,
  device,
  onClose,
  onConfirm,
}: {
  open: boolean;
  device: PairedDevice;
  onClose: () => void;
  onConfirm: (keep: boolean) => Promise<void>;
}) {
  const { t } = useTranslation("library");
  return (
    <AlertConfirmation
      open={open}
      onClose={onClose}
      title={t("library:device.downloads.switchOff.title")}
      confirmLabel={t("library:device.downloads.switchOff.keep")}
      confirmVariant="primary"
      onConfirm={() => onConfirm(true)}
      secondaryLabel={t("library:device.downloads.switchOff.removeAll")}
      secondaryVariant="danger"
      onSecondary={() => onConfirm(false)}
    >
      <p>
        {t("library:device.downloads.switchOff.body", { name: device.name })}
      </p>
    </AlertConfirmation>
  );
}

/**
 * Saving the switch on: download the whole library now, with how much of the
 * device's storage that takes, or only what's added from now on.
 */
export function SwitchOnPrompt({
  open,
  device,
  storage,
  bytes,
  onClose,
  onEverything,
  onNotNow,
}: {
  open: boolean;
  device: PairedDevice;
  /** Null when the device hasn't said how much it has. */
  storage: DeviceStorage | null;
  /** What downloading everything adds. */
  bytes: number;
  onClose: () => void;
  onEverything: () => Promise<void>;
  onNotNow: () => Promise<void>;
}) {
  const { t } = useTranslation("library");
  const free = device.freeBytes;

  return (
    <AlertConfirmation
      open={open}
      onClose={onClose}
      title={t("library:device.downloads.switchOn.title")}
      confirmLabel={t("library:device.downloads.switchOn.everything")}
      confirmVariant="primary"
      onConfirm={onEverything}
      secondaryLabel={t("library:device.downloads.switchOn.notNow")}
      onSecondary={onNotNow}
      hideCancel
    >
      <p>{t("library:device.downloads.switchOn.body")}</p>
      {storage ? (
        <DeviceStorageBar
          className="auto-download__storage"
          storage={storage}
          adding={bytes}
        />
      ) : null}
      {free != null && bytes > free ? (
        <p className="auto-download__warning">
          {t("library:device.downloads.switchOn.tooBig", { name: device.name })}
        </p>
      ) : null}
    </AlertConfirmation>
  );
}
