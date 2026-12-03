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
import {
  showDevicePairedToast,
  showDeviceReconnectedToast,
} from "@/lib/devices/deviceToasts";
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
  PairedDevice,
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
import { useConnectedDevicesStore } from "@/store/useConnectedDevicesStore";
import { DeviceName } from "./DeviceName";
import { HostQrCode } from "./HostQrCode";
import "./ConnectDeviceDialog.css";

type Phase =
  | { kind: "opening" }
  | { kind: "failed"; message: string }
  | { kind: "open"; invite: PairingInvite }
  /** Answered; waiting for the host to finish. */
  | { kind: "answered" }
  /**
   * Closed without pairing; a pairing closes the dialog instead, and an
   * expired code is replaced with a new one.
   */
  | {
      kind: "closed";
      reason: Exclude<PairingCloseReason, "paired" | "expired">;
    };

interface PairingRequest {
  id: number;
  name: string;
  /** The check code: 4 digits the device shows too. */
  code: string;
  /** A paired device already goes by this name. */
  duplicate: boolean;
  /** When the host stops waiting for the answer. */
  expiresAt: number;
}

/** The answer's countdown turns to a warning for its last seconds. */
const ANSWER_LOW_MS = 10_000;

export interface ConnectDeviceDialogProps {
  open: boolean;
  onClose: () => void;
  /** A pairing ended: the device list may have changed. */
  onDevicesChanged: () => void;
}

/**
 * Settings › Devices › Connect a device: opens the pairing window, shows its
 * invite as a QR code, asks "Pair <name>?" when a device
 * presents it, and says why the window closed. A pairing closes the dialog
 * and says so in a toast. Closing the dialog closes the window. A code that
 * expires unused is replaced: the dialog opens a new window, and the old code
 * stays up until the new one is ready.
 *
 * The same code reconnects a device that is already paired: it keeps its
 * pairing, ignores the secret and only takes the addresses. Nothing tells the
 * host that happened, so a paired device that connects while the code shows
 * counts as reconnected, and closes the dialog with its own toast.
 *
 * The invite's secret stays in this component's state. Device names come
 * from the device: they are rendered as isolated plain text.
 */
export function ConnectDeviceDialog({
  open,
  onClose,
  onDevicesChanged,
}: ConnectDeviceDialogProps) {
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

  /** Opens a window; `rotating` keeps the expired code up until it's ready. */
  const start = useCallback(async (rotating = false) => {
    const attempt = ++attemptRef.current;
    if (!rotating) {
      setPhase({ kind: "opening" });
      setRequest(null);
      pairedNameRef.current = null;
    }
    try {
      const invite = await openPairingWindow();
      if (attempt !== attemptRef.current) {
        // Closed or reopened meanwhile: this window isn't wanted.
        void closePairingWindow(invite.generation).catch(() => {});
        return;
      }
      generationRef.current = invite.generation;
      setPhase({ kind: "open", invite });
    } catch (err) {
      if (attempt === attemptRef.current) {
        setPhase({ kind: "failed", message: describeDevicesCommandError(err) });
      }
    }
  }, []);

  const startRef = useRef(start);
  startRef.current = start;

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
          // The host may have numbered the name ("iPhone (2)"): the toast
          // says what the list will. The newest device is the one just paired.
          const asked = pairedNameRef.current;
          void listPairedDevices()
            .then((devices) =>
              devices.reduce<PairedDevice | null>(
                (newest, d) =>
                  newest == null || d.pairedAtMs >= newest.pairedAtMs
                    ? d
                    : newest,
                null,
              ),
            )
            .then((newest) => newest?.name ?? asked)
            .catch(() => asked)
            .then(showDevicePairedToast);
          onCloseRef.current();
          return;
        }
        if (reason === "expired") {
          void startRef.current(true);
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
          code: payload.code,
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

  // A paired device that scans the code reconnects without pairing again.
  const connected = useConnectedDevicesStore((state) => state.connected);
  const seenRef = useRef(connected);
  const waitingForScan = open && phase.kind === "open" && request == null;
  useEffect(() => {
    const before = seenRef.current;
    seenRef.current = connected;
    if (!waitingForScan) return;
    const arrived = [...connected].find((id) => !before.has(id));
    if (arrived == null) return;
    const attempt = attemptRef.current;
    void listPairedDevices()
      .then((devices) => devices.find((d) => d.id === arrived)?.name ?? null)
      .catch(() => null)
      .then((name) => {
        if (attempt !== attemptRef.current) return;
        showDeviceReconnectedToast(name);
        release();
        onCloseRef.current();
      });
  }, [connected, waitingForScan, release]);

  // The answer's countdown while a device waits.
  const counting = request != null;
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
          {t("preferences:devices.connect.title")}
        </ModalTitle>
      </ModalHeader>
      <ModalBody>
        <div
          ref={stageRef}
          className={[
            "connect-device",
            "connect-device__stage",
            !request &&
              phase.kind !== "open" &&
              phase.kind !== "opening" &&
              "connect-device--centered",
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
            <PhaseView phase={phase} />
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
              {t("preferences:devices.connect.decline")}
            </Button>
            <Button
              variant={declineFirst ? "secondary" : "primary"}
              onClick={() => answer(true)}
            >
              {t("preferences:devices.connect.approve")}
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

function PhaseView({ phase }: { phase: Phase }) {
  const { t } = useTranslation("preferences");
  switch (phase.kind) {
    case "opening":
      // The code's own layout, its card empty, so the code draws in where it
      // will stay instead of replacing a line of text.
      return (
        <>
          <p className="connect-device__instructions">
            {t("preferences:devices.connect.instructions")}
          </p>
          <HostQrCode matrix={null} label="" />
          <p className="connect-device__hidden" role="status">
            {t("preferences:devices.connect.opening")}
          </p>
        </>
      );
    case "answered":
      return (
        <p className="preferences__hint" role="status">
          {t("preferences:devices.connect.finishing")}
        </p>
      );
    case "failed":
      return (
        <PairingResult tone="error" message={phase.message} role="alert" />
      );
    case "open":
      return (
        <>
          <p className="connect-device__instructions">
            {t("preferences:devices.connect.instructions")}
          </p>
          <HostQrCode
            // A new code draws itself in again.
            key={phase.invite.generation}
            matrix={phase.invite.qr}
            label={t("preferences:devices.connect.qrLabel")}
          />
          {import.meta.env.DEV ? (
            <details className="connect-device__dev">
              <summary>{t("preferences:devices.connect.devLink")}</summary>
              <code>{phase.invite.uri}</code>
            </details>
          ) : null}
        </>
      );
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
  reason?: Exclude<PairingCloseReason, "paired" | "expired">;
  message: string;
  role?: "status" | "alert";
}) {
  const icon =
    tone === "neutral" ? (
      <IconInfo />
    ) : reason === "notConfirmed" ? (
      <IconClock />
    ) : tone === "warning" ? (
      <IconWarning />
    ) : (
      <IconErrorAlert />
    );
  return (
    <div
      className={`connect-device__result connect-device__result--${tone}`}
      role={role}
      data-tone={tone}
    >
      <span className="connect-device__result-icon" aria-hidden>
        {icon}
      </span>
      <p className="connect-device__result-message">{message}</p>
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
        "connect-device__countdown",
        className,
        low && "connect-device__countdown--low",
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
    <div className="connect-device__prompt" role="alert">
      <p className="connect-device__question">
        <Trans
          t={t}
          i18nKey="preferences:devices.connect.prompt"
          components={{ name: <DeviceName name={request.name} /> }}
        />
      </p>
      <div
        className="connect-device__check"
        role="img"
        aria-label={t("preferences:devices.connect.checkCodeLabel", {
          digits: request.code.split("").join(" "),
        })}
      >
        <span className="connect-device__check-label" aria-hidden>
          {t("preferences:devices.connect.checkCode")}
        </span>
        <span className="connect-device__check-digits" aria-hidden>
          {request.code.split("").map((digit, i) => (
            <span key={i} className="connect-device__check-digit">
              {digit}
            </span>
          ))}
        </span>
      </div>
      {request.duplicate ? (
        <Alert variant="warning" icon={<IconWarning />}>
          {t("preferences:devices.connect.duplicate")}
        </Alert>
      ) : null}
      <p className="preferences__hint">
        {t("preferences:devices.connect.promptBody")}
      </p>
      <Countdown
        className="connect-device__countdown--answer"
        low={left <= ANSWER_LOW_MS}
      >
        {t("preferences:devices.connect.answerWithin", {
          time: formatCountdown(left),
        })}
      </Countdown>
    </div>
  );
}
