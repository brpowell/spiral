import { useCallback, useEffect, useId, useRef, useState } from "react";
import { Trans, useTranslation } from "react-i18next";
import { listen } from "@tauri-apps/api/event";
import {
  describeDevicesCommandError,
  describePairingCloseReason,
  formatCountdown,
  sameDeviceName,
} from "@/lib/devices/libraryHost";
import {
  answerPairingRequest,
  closePairingWindow,
  listPairedDevices,
  openPairingWindow,
  PAIRING_REQUEST_EVENT,
  PAIRING_WINDOW_EVENT,
} from "@/lib/tauri";
import type {
  PairingCloseReason,
  PairingInvite,
  PairingRequestEvent,
  PairingWindowEvent,
  QrMatrix,
} from "@/types/libraryHost";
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
import "./AddDeviceDialog.css";

type Phase =
  | { kind: "opening" }
  | { kind: "failed"; message: string }
  | { kind: "open"; invite: PairingInvite; expiresAt: number }
  /** Answered; waiting for the host to finish. */
  | { kind: "answered" }
  | { kind: "closed"; reason: PairingCloseReason };

interface PairingRequest {
  id: number;
  name: string;
  /** A paired device already goes by this name. */
  duplicate: boolean;
}

export interface AddDeviceDialogProps {
  open: boolean;
  onClose: () => void;
  /** A pairing ended: the device list may have changed. */
  onDevicesChanged: () => void;
}

/**
 * Settings › Devices › Add device: opens the pairing window, shows its
 * invite as a QR code with a countdown, asks "Pair <name>?" when a device
 * presents it, and says why the window closed. Closing the dialog closes
 * the window.
 *
 * The invite's secret stays in this component's state. Device names come
 * from the device: they are rendered as isolated plain text.
 */
export function AddDeviceDialog({
  open,
  onClose,
  onDevicesChanged,
}: AddDeviceDialogProps) {
  const { t } = useTranslation(["preferences", "common"]);
  const titleId = useId();
  const [phase, setPhase] = useState<Phase>({ kind: "opening" });
  const [request, setRequest] = useState<PairingRequest | null>(null);
  const [pairedName, setPairedName] = useState<string | null>(null);
  const [now, setNow] = useState(() => Date.now());

  /** The generation this dialog opened, while its window may be open. */
  const generationRef = useRef<number | null>(null);
  const requestRef = useRef<PairingRequest | null>(null);
  requestRef.current = request;
  /** Bumped on every (re)open and close, so a late answer is dropped. */
  const attemptRef = useRef(0);

  const onDevicesChangedRef = useRef(onDevicesChanged);
  onDevicesChangedRef.current = onDevicesChanged;

  /**
   * Drops any open still in flight, declines a waiting device and closes
   * this dialog's window.
   */
  const release = useCallback(() => {
    attemptRef.current++;
    const waiting = requestRef.current;
    if (waiting) void answerPairingRequest(waiting.id, false).catch(() => {});
    const generation = generationRef.current;
    generationRef.current = null;
    if (generation != null) void closePairingWindow(generation).catch(() => {});
  }, []);

  const start = useCallback(async () => {
    const attempt = ++attemptRef.current;
    setPhase({ kind: "opening" });
    setRequest(null);
    setPairedName(null);
    try {
      const invite = await openPairingWindow();
      if (attempt !== attemptRef.current) {
        // Closed or reopened meanwhile: this window isn't wanted.
        void closePairingWindow(invite.generation).catch(() => {});
        return;
      }
      generationRef.current = invite.generation;
      setNow(Date.now());
      setPhase({
        kind: "open",
        invite,
        expiresAt: Date.now() + invite.expiresInMs,
      });
    } catch (err) {
      if (attempt === attemptRef.current) {
        setPhase({ kind: "failed", message: describeDevicesCommandError(err) });
      }
    }
  }, []);

  // Open the window with the dialog, and close it with the dialog.
  useEffect(() => {
    if (!open) return;
    void start();
    return () => {
      release();
      setRequest(null);
    };
  }, [open, start, release]);

  // How the window stands: only this dialog's generation counts.
  useEffect(() => {
    if (!open) return;
    let active = true;
    const unlisten = listen<PairingWindowEvent>(
      PAIRING_WINDOW_EVENT,
      (event) => {
        if (!active) return;
        const { generation, state, reason } = event.payload;
        if (generation !== generationRef.current || state !== "closed") return;
        generationRef.current = null;
        setRequest(null);
        setPhase({ kind: "closed", reason: reason ?? "closed" });
        onDevicesChangedRef.current();
      },
    );
    return () => {
      active = false;
      void unlisten.then((stop) => stop());
    };
  }, [open]);

  // "Pair <name>?" and its dismissal.
  useEffect(() => {
    if (!open) return;
    let active = true;
    const unlisten = listen<PairingRequestEvent>(
      PAIRING_REQUEST_EVENT,
      (event) => {
        if (!active) return;
        const payload = event.payload;
        if (payload.kind === "dismiss") {
          setRequest((current) =>
            current?.id === payload.id ? null : current,
          );
          return;
        }
        if (generationRef.current == null) {
          // Not this dialog's window: nobody here asked.
          void answerPairingRequest(payload.id, false).catch(() => {});
          return;
        }
        setRequest({ id: payload.id, name: payload.name, duplicate: false });
        void listPairedDevices()
          .then((devices) => {
            if (!active) return;
            const duplicate = devices.some((d) =>
              sameDeviceName(d.name, payload.name),
            );
            setRequest((current) =>
              current?.id === payload.id ? { ...current, duplicate } : current,
            );
          })
          .catch(() => {});
      },
    );
    return () => {
      active = false;
      void unlisten.then((stop) => stop());
    };
  }, [open]);

  // The countdown.
  const counting = phase.kind === "open" && request == null;
  useEffect(() => {
    if (!counting) return;
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [counting]);

  const answer = (approved: boolean) => {
    if (!request) return;
    if (approved) setPairedName(request.name);
    setRequest(null);
    setPhase({ kind: "answered" });
    void answerPairingRequest(request.id, approved).catch(() => {});
  };

  const close = () => {
    release();
    onClose();
  };

  return (
    <Modal open={open} onClose={close} size="sm" labelledBy={titleId}>
      <ModalHeader>
        <ModalTitle id={titleId}>
          {t("preferences:devices.add.title")}
        </ModalTitle>
      </ModalHeader>
      <ModalBody className="add-device">
        {request ? (
          <PairingPrompt request={request} />
        ) : (
          <PhaseView phase={phase} now={now} pairedName={pairedName} />
        )}
      </ModalBody>
      <ModalFooter
        onCancel={request ? undefined : close}
        cancelLabel={t("common:close")}
      >
        {request ? (
          <>
            <Button variant="secondary" onClick={() => answer(false)}>
              {t("preferences:devices.add.decline")}
            </Button>
            <Button variant="primary" onClick={() => answer(true)}>
              {t("preferences:devices.add.approve")}
            </Button>
          </>
        ) : phase.kind === "closed" || phase.kind === "failed" ? (
          <Button variant="secondary" onClick={() => void start()}>
            {t("preferences:devices.add.newCode")}
          </Button>
        ) : null}
      </ModalFooter>
    </Modal>
  );
}

function PhaseView({
  phase,
  now,
  pairedName,
}: {
  phase: Phase;
  now: number;
  pairedName: string | null;
}) {
  const { t } = useTranslation("preferences");
  switch (phase.kind) {
    case "opening":
      return (
        <p className="preferences__hint" role="status">
          {t("preferences:devices.add.opening")}
        </p>
      );
    case "answered":
      return (
        <p className="preferences__hint" role="status">
          {t("preferences:devices.add.finishing")}
        </p>
      );
    case "failed":
      return (
        <Alert variant="error" icon={<IconWarning />}>
          {phase.message}
        </Alert>
      );
    case "open":
      return (
        <>
          <p className="add-device__instructions">
            {t("preferences:devices.add.instructions")}
          </p>
          <QrCode
            matrix={phase.invite.qr}
            label={t("preferences:devices.add.qrLabel")}
          />
          <p className="add-device__countdown" role="timer" aria-live="off">
            {t("preferences:devices.add.expiresIn", {
              time: formatCountdown(phase.expiresAt - now),
            })}
          </p>
          {import.meta.env.DEV ? (
            <details className="add-device__dev">
              <summary>{t("preferences:devices.add.devLink")}</summary>
              <code>{phase.invite.uri}</code>
            </details>
          ) : null}
        </>
      );
    case "closed":
      if (phase.reason === "paired") {
        return (
          <p className="add-device__result" role="status">
            {pairedName != null ? (
              <Trans
                t={t}
                i18nKey="preferences:devices.add.paired"
                components={{ name: <DeviceName name={pairedName} /> }}
              />
            ) : (
              t("preferences:devices.add.pairedUnnamed")
            )}
          </p>
        );
      }
      return (
        <p className="add-device__result" role="status">
          {describePairingCloseReason(phase.reason)}
        </p>
      );
  }
}

function PairingPrompt({ request }: { request: PairingRequest }) {
  const { t } = useTranslation("preferences");
  return (
    <div className="add-device__prompt" role="alert">
      <p className="add-device__question">
        <Trans
          t={t}
          i18nKey="preferences:devices.add.prompt"
          components={{ name: <DeviceName name={request.name} /> }}
        />
      </p>
      {request.duplicate ? (
        <Alert variant="warning" icon={<IconWarning />}>
          {t("preferences:devices.add.duplicate")}
        </Alert>
      ) : null}
      <p className="preferences__hint">
        {t("preferences:devices.add.promptBody")}
      </p>
    </div>
  );
}

/**
 * A device's name: isolated from the text around it, so right-to-left or
 * control characters can't reorder the sentence, and cut with an ellipsis,
 * since 64 wide characters fit the length check. The full name is in the
 * tooltip.
 */
function DeviceName({ name }: { name: string }) {
  return (
    <bdi className="add-device__name" title={name} data-testid="device-name">
      {name}
    </bdi>
  );
}

/** Dark modules on light, whatever the theme, with the 4-module quiet zone. */
function QrCode({ matrix, label }: { matrix: QrMatrix; label: string }) {
  const quiet = 4;
  const span = matrix.size + quiet * 2;
  let path = "";
  matrix.modules.forEach((dark, i) => {
    if (!dark) return;
    const x = (i % matrix.size) + quiet;
    const y = Math.floor(i / matrix.size) + quiet;
    path += `M${x} ${y}h1v1h-1z`;
  });
  return (
    <svg
      className="add-device__qr"
      viewBox={`0 0 ${span} ${span}`}
      role="img"
      aria-label={label}
      shapeRendering="crispEdges"
    >
      <rect width={span} height={span} fill="#fff" />
      <path d={path} fill="#000" />
    </svg>
  );
}
