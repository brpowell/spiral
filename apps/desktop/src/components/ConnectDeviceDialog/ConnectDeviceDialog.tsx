import {
  type CSSProperties,
  type ReactNode,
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
  isLibraryHostError,
  pairingCloseTone,
  type PairingCloseTone,
} from "@/lib/devices/libraryHost";
import {
  answerPairingRequest,
  closePairingWindow,
  listPairedDevices,
  openPairingWindow,
  PAIRING_REQUEST_EVENT,
  setLibraryHostEnabled,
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
  IconCheck,
  IconClock,
  IconErrorAlert,
  IconInfo,
  IconSmartphone,
  IconWarning,
} from "@/components/icons";
import { MODAL_ENTER_MS } from "@/lib/ui/motion";
import { DeviceName } from "@/components/DeviceName/DeviceName";
import { useNavigationStore } from "@/store/useNavigationStore";
import { HostQrCode } from "./HostQrCode";
import "./ConnectDeviceDialog.css";

type Phase =
  | { kind: "opening" }
  | { kind: "failed"; message: string }
  /** Devices aren't allowed to connect: offer to allow them. */
  | { kind: "hostOff"; enabling: boolean }
  | { kind: "open"; invite: PairingInvite }
  /** Answered; waiting for the host to finish. The check code stays up. */
  | { kind: "answered"; code: string }
  /**
   * Closed without pairing; a pairing closes the dialog instead, and an
   * expired code is replaced with a new one.
   */
  | {
      kind: "closed";
      reason: Exclude<PairingCloseReason, RestartReason>;
    };

/**
 * Closes the dialog leaves to itself: a pairing or a reconnect closes it,
 * and the rest go back to step 1 with a new code.
 */
type RestartReason =
  | "paired"
  | "reconnected"
  | "expired"
  | "notConfirmed"
  | "deviceLeft"
  | "declined"
  | "contested";

/** Why the dialog went back to step 1 with a new code. */
type RetryReason = "notConfirmed" | "deviceLeft" | "declined" | "contested";

interface PairingRequest {
  id: number;
  name: string;
  /** The check code: 4 digits the device shows too. */
  code: string;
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
 * Connect a device, from File → Connect a Device or Settings › Devices. One
 * instance is mounted app-wide (see `useConnectDeviceStore`). Opens the
 * pairing window and walks
 * through two steps. 1: scan the invite's QR code. 2: approve the device that
 * asks, comparing the check code it shows with the one here. Says why the
 * window closed. A pairing closes the dialog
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
  const { t } = useTranslation(["dialogs", "common"]);
  const titleId = useId();
  const [phase, setPhase] = useState<Phase>({ kind: "opening" });
  const [request, setRequest] = useState<PairingRequest | null>(null);
  const [now, setNow] = useState(() => Date.now());
  const [retry, setRetry] = useState<RetryReason | null>(null);
  /** The steps' tallest height, so a result doesn't move the dialog. */
  const [stageMinHeight, setStageMinHeight] = useState<number | null>(null);

  /** The generation this dialog opened, while its window may be open. */
  const generationRef = useRef<number | null>(null);
  const requestRef = useRef<PairingRequest | null>(null);
  requestRef.current = request;
  /** When the dialog opened: its code waits for the dialog to finish opening. */
  const openedAtRef = useRef(0);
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
      // Drawing the code is heavy: let the dialog's own entrance finish first,
      // so the two don't share frames.
      const settling = openedAtRef.current + MODAL_ENTER_MS - Date.now();
      if (settling > 0) {
        await new Promise((resolve) => window.setTimeout(resolve, settling));
      }
      if (attempt !== attemptRef.current) {
        // Closed or reopened meanwhile: this window isn't wanted.
        void closePairingWindow(invite.generation).catch(() => {});
        return;
      }
      generationRef.current = invite.generation;
      setPhase({ kind: "open", invite });
    } catch (err) {
      if (attempt !== attemptRef.current) return;
      if (isLibraryHostError(err) && err.kind === "notRunning") {
        setPhase({ kind: "hostOff", enabling: false });
        return;
      }
      setPhase({ kind: "failed", message: describeDevicesCommandError(err) });
    }
  }, []);

  /** Turns on "Allow devices…" from the dialog, then makes a code. */
  const allowDevices = useCallback(async () => {
    const attempt = attemptRef.current;
    setPhase({ kind: "hostOff", enabling: true });
    try {
      const status = await setLibraryHostEnabled(true);
      if (attempt !== attemptRef.current) return;
      if (status.error) {
        setPhase({
          kind: "failed",
          message: describeDevicesCommandError(status.error),
        });
        return;
      }
      await start();
    } catch (err) {
      if (attempt === attemptRef.current) {
        setPhase({ kind: "failed", message: describeDevicesCommandError(err) });
      }
    }
  }, [start]);

  const startRef = useRef(start);
  startRef.current = start;

  // Open the window with the dialog, and close it with the dialog. Each
  // opening starts fresh: everything goes back to how the dialog first
  // mounts, so a reopened dialog's first frame is step 1 waiting for its
  // code, not the last session's step 2. (The closing panel keeps showing
  // what it showed: it animates out as it was.)
  useEffect(() => {
    if (!open) return;
    openedAtRef.current = Date.now();
    void start();
    return () => {
      release();
      setPhase({ kind: "opening" });
      setRequest(null);
      setRetry(null);
      setStageMinHeight(null);
      pairedNameRef.current = null;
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
        const { generation, state, reason, deviceId } = event.payload;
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
            .then((newest) => {
              if (newest != null)
                useNavigationStore.getState().openDevice(newest.id);
              return newest?.name ?? asked;
            })
            .catch(() => asked)
            .then(showDevicePairedToast);
          onCloseRef.current();
          return;
        }
        if (reason === "reconnected") {
          // A paired device scanned the code to find this computer again,
          // whether or not it was connected already. Nothing new is paired.
          void listPairedDevices()
            .then((devices) => devices.find((d) => d.id === deviceId)?.name)
            .catch(() => undefined)
            .then((name) => showDeviceReconnectedToast(name ?? null));
          onCloseRef.current();
          return;
        }
        if (reason === "expired") {
          // Nobody used the code, so an earlier attempt's note is old news.
          setRetry(null);
          void startRef.current(true);
          return;
        }
        if (
          reason === "notConfirmed" ||
          reason === "deviceLeft" ||
          reason === "declined" ||
          // A second device used the code while one was asking: neither
          // pairs, and the prompt is gone.
          reason === "contested"
        ) {
          // The device used the code, so it's spent: back to step 1, where a
          // new one draws in.
          setRetry(reason);
          void startRef.current();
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
        setRetry(null);
        setRequest({
          id: payload.id,
          name: payload.name,
          code: payload.code,
          expiresAt: Date.now() + payload.expiresInMs,
        });
      },
    );
    return () => {
      active = false;
      void unlisten.then((stop) => stop());
    };
  }, [open]);

  // The answer's countdown while a device waits.
  const counting = request != null;
  useEffect(() => {
    if (!counting) return;
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [counting]);

  // Answering disables the button that was pressed: focus moves to Cancel,
  // not to the page.
  const cancelRef = useRef<HTMLButtonElement>(null);
  const focusCancelRef = useRef(false);
  const answer = (approved: boolean) => {
    if (!request) return;
    if (approved) pairedNameRef.current = request.name;
    focusCancelRef.current = true;
    setRequest(null);
    setPhase({ kind: "answered", code: request.code });
    void answerPairingRequest(request.id, approved).catch(() => {});
  };
  useEffect(() => {
    if (!focusCancelRef.current || request != null) return;
    focusCancelRef.current = false;
    cancelRef.current?.focus();
  }, [request, phase]);

  const close = () => {
    release();
    onClose();
  };

  // The steps keep their height for a result, so the dialog doesn't change
  // size (and move) when the window closes.
  const stageRef = useRef<HTMLDivElement>(null);
  const showingSteps =
    phase.kind === "opening" ||
    phase.kind === "open" ||
    phase.kind === "answered";
  useLayoutEffect(() => {
    const stage = stageRef.current;
    if (!showingSteps || !stage) return;
    const height = stage.offsetHeight;
    setStageMinHeight((current) => Math.max(current ?? 0, height));
    // A request, its warning or an answer can each make the steps taller.
  }, [showingSteps, request, phase]);

  return (
    <Modal
      open={open}
      onClose={close}
      size="xl"
      panelClassName="connect-device-panel"
      labelledBy={titleId}
    >
      <ModalHeader>
        <ModalTitle id={titleId}>{t("dialogs:connectDevice.title")}</ModalTitle>
      </ModalHeader>
      <ModalBody>
        <div
          ref={stageRef}
          className={[
            "connect-device",
            "connect-device__stage",
            !showingSteps && "connect-device--centered",
          ]
            .filter(Boolean)
            .join(" ")}
          style={
            stageMinHeight != null ? { minHeight: stageMinHeight } : undefined
          }
        >
          {showingSteps ? (
            <ol className="connect-device__steps">
              <ScanStep phase={phase} scanned={request != null} retry={retry} />
              <ApproveStep phase={phase} request={request} now={now} />
            </ol>
          ) : (
            <PhaseResult phase={phase} onAllowDevices={allowDevices} />
          )}
        </div>
      </ModalBody>
      {/*
        Cancel on the left, as in other dialogs. Decline and Approve stay in
        place, disabled until a device asks, so neither turns into another
        button under the cursor.
      */}
      <ModalFooter
        onCancel={showingSteps ? close : undefined}
        cancelRef={cancelRef}
      >
        {showingSteps ? (
          <>
            <Button
              variant="secondary"
              disabled={request == null}
              onClick={() => answer(false)}
            >
              {t("dialogs:connectDevice.decline")}
            </Button>
            <Button
              variant="primary"
              disabled={request == null}
              onClick={() => answer(true)}
            >
              {t("dialogs:connectDevice.approve")}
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

type StepState = "waiting" | "active" | "done";

/** One numbered step: its title and text, with what it's about beside them. */
function Step({
  number,
  state,
  title,
  aside,
  children,
}: {
  number: number;
  state: StepState;
  title: ReactNode;
  aside: ReactNode;
  children: ReactNode;
}) {
  return (
    <li className="connect-device__step" data-state={state}>
      <span className="connect-device__step-number" aria-hidden>
        {state === "done" ? <IconCheck /> : number}
      </span>
      <div className="connect-device__step-text">
        <h3 className="connect-device__step-title">{title}</h3>
        {children}
      </div>
      <div className="connect-device__step-aside">{aside}</div>
    </li>
  );
}

/** Step 1: the code to scan, its card empty while the code is made. */
function ScanStep({
  phase,
  scanned,
  retry,
}: {
  phase: Phase;
  /** A device scanned the code and asks to pair. */
  scanned: boolean;
  /** Why the step came back with a new code. */
  retry: RetryReason | null;
}) {
  const { t } = useTranslation("dialogs");
  const answered = phase.kind === "answered";
  return (
    <Step
      number={1}
      state={scanned || answered ? "done" : "active"}
      title={t("dialogs:connectDevice.scanTitle")}
      aside={
        phase.kind === "open" ? (
          <HostQrCode
            // A new code draws itself in again.
            key={phase.invite.generation}
            matrix={phase.invite.qr}
            label={t("dialogs:connectDevice.qrLabel")}
          />
        ) : (
          // The code's own card, empty, so the code draws in where it will
          // stay; after an answer it stays empty.
          <HostQrCode matrix={null} label="" />
        )
      }
    >
      <p className="connect-device__hint">
        {t("dialogs:connectDevice.instructions")}
      </p>
      {retry ? (
        <Alert
          className="connect-device__retry"
          // Declining was the user's own answer: nothing to warn about.
          variant={retry === "declined" ? "info" : "warning"}
          icon={
            retry === "declined" ? (
              <IconInfo />
            ) : retry === "contested" ? (
              <IconWarning />
            ) : (
              <IconClock />
            )
          }
          role="status"
        >
          {t(`dialogs:connectDevice.retry.${retry}`)}
        </Alert>
      ) : null}
      {phase.kind === "opening" ? (
        <p className="connect-device__hidden" role="status">
          {t("dialogs:connectDevice.opening")}
        </p>
      ) : null}
    </Step>
  );
}

/** Step 2: "Pair <name>?", with the check code to compare with the device. */
function ApproveStep({
  phase,
  request,
  now,
}: {
  phase: Phase;
  request: PairingRequest | null;
  now: number;
}) {
  const { t } = useTranslation("dialogs");
  const code = request?.code ?? (phase.kind === "answered" ? phase.code : null);
  return (
    <Step
      number={2}
      state={request || phase.kind === "answered" ? "active" : "waiting"}
      title={
        request ? (
          // The question replaces the title, and is read out when it comes.
          <span className="connect-device__question" role="alert">
            <Trans
              t={t}
              i18nKey="dialogs:connectDevice.prompt"
              components={{ name: <DeviceName name={request.name} /> }}
            />
          </span>
        ) : (
          t("dialogs:connectDevice.approveTitle")
        )
      }
      aside={<CheckCode code={code} />}
    >
      <p className="connect-device__hint">
        {t("dialogs:connectDevice.approveHint")}
      </p>
      {/*
        One line, always there: the countdown while a device waits, then
        "Finishing…", so neither moves the dialog when it comes.
      */}
      {request ? (
        <Countdown
          className="connect-device__countdown--answer"
          low={request.expiresAt - now <= ANSWER_LOW_MS}
        >
          {t("dialogs:connectDevice.answerWithin", {
            time: formatCountdown(request.expiresAt - now),
          })}
        </Countdown>
      ) : phase.kind === "answered" ? (
        <p className="connect-device__hint" role="status">
          {t("dialogs:connectDevice.finishing")}
        </p>
      ) : (
        <p
          className="connect-device__hint connect-device__placeholder"
          aria-hidden
        >
          {"\u00a0"}
        </p>
      )}
    </Step>
  );
}

/** Four boxes: empty until a device asks, then its check code. */
function CheckCode({ code }: { code: string | null }) {
  const { t } = useTranslation("dialogs");
  const digits = code?.split("") ?? ["", "", "", ""];
  return (
    <div
      className="connect-device__check"
      {...(code
        ? {
            role: "img",
            "aria-label": t("dialogs:connectDevice.checkCodeLabel", {
              digits: digits.join(" "),
            }),
          }
        : { "aria-hidden": true })}
    >
      {digits.map((digit, i) => (
        <span
          key={i}
          className="connect-device__check-digit"
          data-filled={digit !== "" || undefined}
          style={{ "--digit-index": i } as CSSProperties}
          aria-hidden
        >
          {digit}
        </span>
      ))}
    </div>
  );
}

/** The window couldn't open, or closed without pairing. */
function PhaseResult({
  phase,
  onAllowDevices,
}: {
  phase: Phase;
  onAllowDevices: () => void;
}) {
  const { t } = useTranslation("dialogs");
  switch (phase.kind) {
    case "hostOff":
      return (
        <PairingResult
          tone="neutral"
          className="connect-device__result--host-off"
          icon={<IconSmartphone />}
          message={t("dialogs:connectDevice.hostOff")}
        >
          <Button
            variant="primary"
            isLoading={phase.enabling}
            loadingLabel={t("dialogs:connectDevice.allowingDevices")}
            onClick={onAllowDevices}
          >
            {t("dialogs:connectDevice.allowDevices")}
          </Button>
        </PairingResult>
      );
    case "failed":
      return (
        <PairingResult tone="error" message={phase.message} role="alert" />
      );
    case "closed":
      return (
        <PairingResult
          tone={pairingCloseTone(phase.reason)}
          message={describePairingCloseReason(phase.reason)}
        />
      );
    default:
      return null;
  }
}

/** Why the window closed, or why it couldn't open: an icon in its tone. */
function PairingResult({
  tone,
  message,
  role = "status",
  icon: customIcon,
  className,
  children,
}: {
  tone: PairingCloseTone;
  message: string;
  role?: "status" | "alert";
  /** In place of the tone's own icon. */
  icon?: ReactNode;
  className?: string;
  /** What to do about it, under the message. */
  children?: ReactNode;
}) {
  const icon =
    customIcon ??
    (tone === "neutral" ? (
      <IconInfo />
    ) : tone === "warning" ? (
      <IconWarning />
    ) : (
      <IconErrorAlert />
    ));
  return (
    <div
      className={[
        "connect-device__result",
        `connect-device__result--${tone}`,
        className,
      ]
        .filter(Boolean)
        .join(" ")}
      role={role}
      data-tone={tone}
    >
      <span className="connect-device__result-icon" aria-hidden>
        {icon}
      </span>
      <p className="connect-device__result-message">{message}</p>
      {children}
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
