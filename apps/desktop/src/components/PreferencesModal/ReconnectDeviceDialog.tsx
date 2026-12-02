import { useEffect, useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { describeDevicesCommandError } from "@/lib/devices/libraryHost";
import { getReconnectCode } from "@/lib/tauri";
import type { ReconnectCode } from "@/types/libraryHost";
import { Alert } from "@/components/common/Alert/Alert";
import { Button } from "@/components/common/Button/Button";
import {
  Modal,
  ModalBody,
  ModalFooter,
  ModalHeader,
  ModalTitle,
} from "@/components/common/Modal/Modal";
import { IconWarning } from "@/components/icons";
import { HostQrCode } from "./HostQrCode";
import "./AddDeviceDialog.css";

type Phase =
  | { kind: "loading" }
  | { kind: "failed"; message: string }
  | { kind: "shown"; code: ReconnectCode };

export interface ReconnectDeviceDialogProps {
  open: boolean;
  onClose: () => void;
  /**
   * Where the host listens now, such as its port and addresses joined. The
   * code is fetched again when it changes, so it never shows stale ones.
   */
  hostKey: string;
}

/**
 * Settings › Devices › Reconnect a device: the host's addresses and key pin
 * as a QR code, for a paired device that can't find this computer any more.
 * The device keeps its pairing if the pin matches and only takes the new
 * addresses. The code holds no secret and opens no pairing window.
 */
export function ReconnectDeviceDialog({
  open,
  onClose,
  hostKey,
}: ReconnectDeviceDialogProps) {
  const { t } = useTranslation(["preferences", "common"]);
  const titleId = useId();
  const [phase, setPhase] = useState<Phase>({ kind: "loading" });

  useEffect(() => {
    if (!open) return;
    let active = true;
    setPhase({ kind: "loading" });
    getReconnectCode()
      .then((code) => {
        if (active) setPhase({ kind: "shown", code });
      })
      .catch((err: unknown) => {
        if (active) {
          setPhase({
            kind: "failed",
            message: describeDevicesCommandError(err),
          });
        }
      });
    return () => {
      active = false;
    };
  }, [open, hostKey]);

  return (
    <Modal open={open} onClose={onClose} size="sm" labelledBy={titleId}>
      <ModalHeader>
        <ModalTitle id={titleId}>
          {t("preferences:devices.reconnect.title")}
        </ModalTitle>
      </ModalHeader>
      <ModalBody className="add-device">
        {phase.kind === "loading" ? (
          <p className="preferences__hint" role="status">
            {t("preferences:devices.reconnect.loading")}
          </p>
        ) : phase.kind === "failed" ? (
          <Alert variant="error" icon={<IconWarning />}>
            {phase.message}
          </Alert>
        ) : (
          <>
            <p className="add-device__instructions">
              {t("preferences:devices.reconnect.instructions")}
            </p>
            <HostQrCode
              matrix={phase.code.qr}
              label={t("preferences:devices.reconnect.qrLabel")}
            />
            <p className="preferences__hint">
              {t("preferences:devices.reconnect.notPairing")}
            </p>
            {import.meta.env.DEV ? (
              <details className="add-device__dev">
                <summary>{t("preferences:devices.reconnect.devLink")}</summary>
                <code>{phase.code.uri}</code>
              </details>
            ) : null}
          </>
        )}
      </ModalBody>
      <ModalFooter>
        <Button variant="secondary" onClick={onClose}>
          {t("common:close")}
        </Button>
      </ModalFooter>
    </Modal>
  );
}
