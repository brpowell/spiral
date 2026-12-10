import { useEffect, useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { AlertConfirmation } from "@/components/common/AlertConfirmation/AlertConfirmation";
import { Checkbox } from "@/components/common/Checkbox/Checkbox";
import {
  Field,
  FieldContent,
  FieldDescription,
  FieldLabel,
} from "@/components/common/Field/Field";
import { Switch } from "@/components/common/Switch/Switch";
import type { DeviceDownloadsState } from "@/hooks/useDeviceDownloads";
import { describeDevicesCommandError } from "@/lib/devices/libraryHost";
import { formatStorageSize } from "@/lib/format/formatBytes";
import { editDeviceDownloads } from "@/lib/tauri";
import type {
  DownloadsEdit,
  PairedDevice,
  SwitchOnPreview,
} from "@/types/libraryHost";
import "./AutoDownloadField.css";

/**
 * "Download the whole library": the switch, and what each way of turning it
 * asks first.
 */
export function AutoDownloadField({
  device,
  downloads,
}: {
  device: PairedDevice;
  downloads: DeviceDownloadsState;
}) {
  const { t } = useTranslation("library");
  const switchId = useId();
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [prompt, setPrompt] = useState<"on" | "off" | null>(null);
  const summary = downloads.loaded?.summary;
  const shownError = error ?? downloads.error;

  const edit = async (change: DownloadsEdit) => {
    setBusy(true);
    setError(null);
    try {
      await editDeviceDownloads(device.id, change);
      await downloads.reload();
    } catch (err) {
      setError(describeDevicesCommandError(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="auto-download">
      <Field orientation="horizontal">
        <Switch
          id={switchId}
          checked={summary?.auto ?? false}
          disabled={summary == null || busy}
          onChange={(e) => setPrompt(e.target.checked ? "on" : "off")}
        />
        <FieldContent>
          <FieldLabel htmlFor={switchId}>
            {t("library:device.downloads.auto")}
          </FieldLabel>
          <FieldDescription>
            {summary?.auto
              ? t("library:device.downloads.autoOnDescription")
              : t("library:device.downloads.autoOffDescription")}
          </FieldDescription>
        </FieldContent>
      </Field>
      {shownError ? (
        <p className="auto-download__error" role="alert">
          {shownError}
        </p>
      ) : null}
      {summary ? (
        <SwitchOnPrompt
          open={prompt === "on"}
          device={device}
          preview={summary.switchOn}
          onClose={() => setPrompt(null)}
          onConfirm={(clearExclusions) =>
            edit({ op: "switchOn", clearExclusions })
          }
        />
      ) : null}
      <AlertConfirmation
        open={prompt === "off"}
        onClose={() => setPrompt(null)}
        title={t("library:device.downloads.switchOff.title")}
        confirmLabel={t("library:device.downloads.switchOff.keep")}
        confirmVariant="primary"
        onConfirm={() => edit({ op: "switchOff", keep: true })}
        secondaryLabel={t("library:device.downloads.switchOff.removeAll")}
        secondaryVariant="danger"
        onSecondary={() => edit({ op: "switchOff", keep: false })}
      >
        <p>
          {t("library:device.downloads.switchOff.body", { name: device.name })}
        </p>
      </AlertConfirmation>
    </div>
  );
}

/**
 * "Download the whole library?": what will download, how big it is and the
 * device's free space, and the tracks the user removed earlier, which stay
 * off unless "Include them too" is checked.
 */
function SwitchOnPrompt({
  open,
  device,
  preview,
  onClose,
  onConfirm,
}: {
  open: boolean;
  device: PairedDevice;
  preview: SwitchOnPreview;
  onClose: () => void;
  onConfirm: (clearExclusions: boolean) => Promise<void>;
}) {
  const { t } = useTranslation("library");
  const [include, setInclude] = useState(false);
  useEffect(() => {
    if (open) setInclude(false);
  }, [open]);

  const tracks = include ? preview.tracksWithExcluded : preview.tracks;
  const bytes = include ? preview.bytesWithExcluded : preview.bytes;
  const free = device.freeBytes;

  return (
    <AlertConfirmation
      open={open}
      onClose={onClose}
      title={t("library:device.downloads.switchOn.title")}
      confirmLabel={t("library:device.downloads.switchOn.confirm")}
      confirmVariant="primary"
      onConfirm={() => onConfirm(include)}
    >
      <p>
        {tracks > 0
          ? t("library:device.downloads.switchOn.body", {
              count: tracks,
              size: formatStorageSize(bytes),
              name: device.name,
            })
          : t("library:device.downloads.switchOn.nothing", {
              name: device.name,
            })}{" "}
        {free != null
          ? t("library:device.downloads.switchOn.free", {
              free: formatStorageSize(free),
            })
          : null}
      </p>
      {free != null && bytes > free ? (
        <p className="auto-download__warning">
          {t("library:device.downloads.switchOn.tooBig", { name: device.name })}
        </p>
      ) : null}
      {preview.excluded > 0 ? (
        <>
          <p>
            {t("library:device.downloads.switchOn.excluded", {
              count: preview.excluded,
            })}
          </p>
          <Checkbox
            checked={include}
            onChange={(e) => setInclude(e.target.checked)}
          >
            {t("library:device.downloads.switchOn.includeExcluded")}
          </Checkbox>
        </>
      ) : null}
    </AlertConfirmation>
  );
}
