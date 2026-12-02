import {
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { Trans, useTranslation } from "react-i18next";
import { listen } from "@tauri-apps/api/event";
import { showDevicePairedToast } from "@/lib/devices/devicePairedToast";
import {
  describeDevicesCommandError,
  describePairingCloseReason,
  formatCountdown,
  pairingCloseTone,
  sameDeviceName,
  type PairingCloseTone,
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
import {
  IconClock,
  IconErrorAlert,
  IconInfo,
  IconWarning,
} from "@/components/icons";
import { DeviceName } from "./DeviceName";
import { HostQrCode } from "./HostQrCode";
import "./AddDeviceDialog.css";

type Phase =
  | { kind: "opening" }
  | { kind: "failed"; message: string }
  | { kind: "open"; invite: PairingInvite; expiresAt: number }
  /** Answered; waiting for the host to finish. */
  | { kind: "answered" }
  /** Closed without pairing; a pairing closes the dialog instead. */
  | { kind: "closed"; reason: Exclude<PairingCloseReason, "paired"> };

interface PairingRequest {
  id: number;
  name: string;
  /** A paired device already goes by this name. */
  duplicate: boolean;
  /** When the host stops waiting for the answer. */
  expiresAt: number;
}

/** The code's countdown turns to a warning for its last seconds. */
const CODE_LOW_MS = 15_000;
/** So does the answer's. */
const ANSWER_LOW_MS = 10_000;

export interface AddDeviceDialogProps {
  open: boolean;
  onClose: () => void;
  /** A pairing ended: the device list may have changed. */
  onDevicesChanged: () => void;
}

/**
 * Settings › Devices › Add device: opens the pairing window, shows its
 * invite as a QR code with a countdown, asks "Pair <name>?" when a device
 * presents it, and says why the window closed. A pairing closes the dialog
 * and says so in a toast. Closing the dialog closes the window.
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
  const [now, setNow] = useState(() => Date.now());

  /** The generation this dialog opened, while its window may be open. */
  const generationRef = useRef<number | null>(null);
  const requestRef = useRef<PairingRequest | null>(null);
  requestRef.current = request;
  /** Bumped on every (re)open and close, so a late answer is dropped. */
  const attemptRef = useRef(0);

  const onDevicesChangedRef = useRef(onDevicesChanged);
  onDevicesChangedRef.current = onDevicesChanged;
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;
  /** The name approved last, for the toast once the host stores it. */
  const pairedNameRef = useRef<string | null>(null);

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
    pairedNameRef.current = null;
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
        onDevicesChangedRef.current();
        if (reason === "paired") {
          showDevicePairedToast(pairedNameRef.current);
          onCloseRef.current();
          return;
        }
        setPhase({ kind: "closed", reason: reason ?? "closed" });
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
        setNow(Date.now());
        setRequest({
          id: payload.id,
          name: payload.name,
          duplicate: false,
          expiresAt: Date.now() + payload.expiresInMs,
        });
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

  // The code's countdown, and the answer's while a device waits.
  const counting = phase.kind === "open";
  useEffect(() => {
    if (!counting) return;
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [counting]);

  const answer = (approved: boolean) => {
    if (!request) return;
    if (approved) pairedNameRef.current = request.name;
    setRequest(null);
    setPhase({ kind: "answered" });
    void answerPairingRequest(request.id, approved).catch(() => {});
  };

  const close = () => {
    release();
    onClose();
  };

  // Every step keeps the QR code step's height, so the dialog doesn't change
  // size (and move) as it goes from the code to the prompt to the result.
  const stageRef = useRef<HTMLDivElement>(null);
  const [stageMinHeight, setStageMinHeight] = useState<number | null>(null);
  const showingCode = phase.kind === "open" && request == null;
  useLayoutEffect(() => {
    const stage = stageRef.current;
    if (!showingCode || !stage) return;
    const height = stage.offsetHeight;
    setStageMinHeight((current) => Math.max(current ?? 0, height));
  }, [showingCode]);

  // A same-name device is likely an impostor: declining is the safe answer,
  // so it takes the emphasis.
  const declineFirst = request?.duplicate ?? false;

  return (
    <Modal open={open} onClose={close} size="sm" labelledBy={titleId}>
      <ModalHeader>
        <ModalTitle id={titleId}>
          {t("preferences:devices.add.title")}
        </ModalTitle>
      </ModalHeader>
      <ModalBody>
        <div
          ref={stageRef}
          className={[
            "add-device",
            "add-device__stage",
            !request && phase.kind !== "open" && "add-device--centered",
          ]
            .filter(Boolean)
            .join(" ")}
          style={
            stageMinHeight != null ? { minHeight: stageMinHeight } : undefined
          }
        >
          {request ? (
            <PairingPrompt request={request} now={now} />
          ) : (
            <PhaseView phase={phase} now={now} />
          )}
        </div>
      </ModalBody>
      <ModalFooter>
        {request ? (
          <>
            <Button
              variant={declineFirst ? "primary" : "secondary"}
              onClick={() => answer(false)}
            >
              {t("preferences:devices.add.decline")}
            </Button>
            <Button
              variant={declineFirst ? "secondary" : "primary"}
              onClick={() => answer(true)}
            >
              {t("preferences:devices.add.approve")}
            </Button>
          </>
        ) : (
          <Button variant="secondary" onClick={close}>
            {t("common:close")}
          </Button>
        )}
      </ModalFooter>
    </Modal>
  );
}

function PhaseView({ phase, now }: { phase: Phase; now: number }) {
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
        <PairingResult tone="error" message={phase.message} role="alert" />
      );
    case "open": {
      const left = phase.expiresAt - now;
      return (
        <>
          <p className="add-device__instructions">
            {t("preferences:devices.add.instructions")}
          </p>
          <HostQrCode
            matrix={phase.invite.qr}
            label={t("preferences:devices.add.qrLabel")}
          />
          <Countdown
            className="add-device__countdown--code"
            low={left <= CODE_LOW_MS}
          >
            {t("preferences:devices.add.expiresIn", {
              time: formatCountdown(left),
            })}
          </Countdown>
          {import.meta.env.DEV ? (
            <details className="add-device__dev">
              <summary>{t("preferences:devices.add.devLink")}</summary>
              <code>{phase.invite.uri}</code>
            </details>
          ) : null}
        </>
      );
    }
    case "closed":
      return (
        <PairingResult
          tone={pairingCloseTone(phase.reason)}
          reason={phase.reason}
          message={describePairingCloseReason(phase.reason)}
        />
      );
  }
}

/** Why the window closed, or why it couldn't open: an icon in its tone. */
function PairingResult({
  tone,
  reason,
  message,
  role = "status",
}: {
  tone: PairingCloseTone;
  reason?: Exclude<PairingCloseReason, "paired">;
  message: string;
  role?: "status" | "alert";
}) {
  const icon =
    tone === "neutral" ? (
      <IconInfo />
    ) : reason === "expired" || reason === "notConfirmed" ? (
      <IconClock />
    ) : tone === "warning" ? (
      <IconWarning />
    ) : (
      <IconErrorAlert />
    );
  return (
    <div
      className={`add-device__result add-device__result--${tone}`}
      role={role}
      data-tone={tone}
    >
      <span className="add-device__result-icon" aria-hidden>
        {icon}
      </span>
      <p className="add-device__result-message">{message}</p>
    </div>
  );
}

function Countdown({
  className,
  low,
  children,
}: {
  className: string;
  low: boolean;
  children: string;
}) {
  return (
    <p
      className={[
        "add-device__countdown",
        className,
        low && "add-device__countdown--low",
      ]
        .filter(Boolean)
        .join(" ")}
      role="timer"
      aria-live="off"
    >
      {children}
    </p>
  );
}

function PairingPrompt({
  request,
  now,
}: {
  request: PairingRequest;
  now: number;
}) {
  const { t } = useTranslation("preferences");
  const left = request.expiresAt - now;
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
      <Countdown
        className="add-device__countdown--answer"
        low={left <= ANSWER_LOW_MS}
      >
        {t("preferences:devices.add.answerWithin", {
          time: formatCountdown(left),
        })}
      </Countdown>
    </div>
  );
}
