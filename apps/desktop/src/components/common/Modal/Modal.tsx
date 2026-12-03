import { AnimatePresence, motion } from "framer-motion";
import {
  useCallback,
  useEffect,
  useRef,
  type ReactNode,
  type RefObject,
} from "react";
import { createPortal } from "react-dom";
import {
  releasedOutsidePanel,
  shouldDismissModalOnBackdropRelease,
} from "@/lib/ui/modalBackdropDismiss";
import {
  isTopModalLayer,
  popModalLayer,
  pushModalLayer,
} from "@/lib/ui/modalStack";
import { backdropMotion, panelMotion } from "@/lib/ui/motion";
import { t } from "@/lib/i18n/i18n";
import { Button } from "@/components/common/Button/Button";
import { IconClose } from "@/components/icons";
import { FitContentContext } from "./FitContentContext";
import { useFitModalHeight } from "./useFitModalHeight";
import "./Modal.css";

export type ModalSize = "sm" | "md" | "lg" | "xl" | "editor";

export interface ModalProps {
  open: boolean;
  onClose: () => void;
  children: ReactNode;
  size?: ModalSize;
  panelClassName?: string;
  panelRef?: RefObject<HTMLDivElement | null>;
  labelledBy?: string;
  /** When false, backdrop click and Escape do not call onClose. Default true. */
  dismissible?: boolean;
  /**
   * Hug the panel to its content, up to max-height, and animate height changes.
   * The top edge stays put unless the new height would leave the backdrop.
   */
  fitContent?: boolean;
}

export function Modal({
  open,
  onClose,
  children,
  size = "lg",
  panelClassName,
  panelRef,
  labelledBy,
  dismissible = true,
  fitContent = false,
}: ModalProps) {
  const backdropRef = useRef<HTMLDivElement>(null);
  const panelNodeRef = useRef<HTMLDivElement | null>(null);
  const layerIdRef = useRef<symbol | null>(null);

  const setPanelNode = useCallback(
    (node: HTMLDivElement | null) => {
      panelNodeRef.current = node;
      if (panelRef) {
        panelRef.current = node;
      }
    },
    [panelRef],
  );

  useEffect(() => {
    if (!open) return;
    const id = pushModalLayer();
    layerIdRef.current = id;
    return () => {
      popModalLayer(id);
      if (layerIdRef.current === id) layerIdRef.current = null;
    };
  }, [open]);

  useEffect(() => {
    if (!open || !dismissible) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      const id = layerIdRef.current;
      if (id == null || !isTopModalLayer(id)) return;
      onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, onClose, dismissible]);

  useEffect(() => {
    if (!open || !dismissible) return;

    let pressedOutsidePanel = false;

    const onMouseDown = (e: MouseEvent) => {
      const backdrop = backdropRef.current;
      const panel = panelNodeRef.current;
      if (!backdrop || !panel) return;
      // A title-bar press passes through the scrim and must not arm dismiss.
      pressedOutsidePanel = releasedOutsidePanel(
        backdrop,
        panel,
        e.target as Node,
      );
    };

    const onMouseUp = (e: MouseEvent) => {
      if (e.button !== 0) return;

      const id = layerIdRef.current;
      if (id == null || !isTopModalLayer(id)) return;

      const backdrop = backdropRef.current;
      const panel = panelNodeRef.current;
      if (!backdrop || !panel) return;

      const target = e.target as Node;
      if (
        shouldDismissModalOnBackdropRelease(
          pressedOutsidePanel,
          releasedOutsidePanel(backdrop, panel, target),
        )
      ) {
        onClose();
      }
      pressedOutsidePanel = false;
    };

    window.addEventListener("mousedown", onMouseDown, true);
    window.addEventListener("mouseup", onMouseUp, true);
    return () => {
      window.removeEventListener("mousedown", onMouseDown, true);
      window.removeEventListener("mouseup", onMouseUp, true);
    };
  }, [open, onClose, dismissible]);

  useFitModalHeight(open && fitContent, panelNodeRef, backdropRef);

  const panelClasses = [
    "modal-panel",
    `modal-panel--${size}`,
    fitContent && "modal-panel--fit",
    panelClassName,
  ]
    .filter(Boolean)
    .join(" ");

  return createPortal(
    <AnimatePresence>
      {open && (
        <motion.div
          ref={backdropRef}
          className="modal-backdrop"
          {...backdropMotion}
        >
          <motion.div
            ref={setPanelNode}
            className={panelClasses}
            role="dialog"
            aria-modal="true"
            aria-labelledby={labelledBy}
            {...panelMotion}
          >
            <FitContentContext.Provider value={fitContent}>
              {children}
            </FitContentContext.Provider>
          </motion.div>
        </motion.div>
      )}
    </AnimatePresence>,
    document.body,
  );
}

export function ModalHeader({
  children,
  className,
  fade = false,
}: {
  children: ReactNode;
  className?: string;
  /** Soft edge into the body when content scrolls under the header. */
  fade?: boolean;
}) {
  return (
    <header
      className={["modal-header", fade && "modal-header--fade", className]
        .filter(Boolean)
        .join(" ")}
    >
      {children}
    </header>
  );
}

export function ModalHeaderMain({
  children,
  className,
}: {
  children: ReactNode;
  className?: string;
}) {
  return (
    <div
      className={["modal-header__main", className].filter(Boolean).join(" ")}
    >
      {children}
    </div>
  );
}

export function ModalHeaderActions({
  children,
  className,
}: {
  children: ReactNode;
  className?: string;
}) {
  return (
    <div
      className={["modal-header__actions", className].filter(Boolean).join(" ")}
    >
      {children}
    </div>
  );
}

export function ModalTitle({
  id,
  children,
  className,
}: {
  id?: string;
  children: ReactNode;
  className?: string;
}) {
  return (
    <h2
      id={id}
      className={["modal-title", className].filter(Boolean).join(" ")}
    >
      {children}
    </h2>
  );
}

export function ModalDescription({
  children,
  className,
}: {
  children: ReactNode;
  className?: string;
}) {
  return (
    <p className={["modal-description", className].filter(Boolean).join(" ")}>
      {children}
    </p>
  );
}

export function ModalCloseButton({
  onClick,
  className,
  label = t("common:close"),
}: {
  onClick: () => void;
  className?: string;
  label?: string;
}) {
  return (
    <Button
      variant="ghost"
      size="md"
      iconOnly
      className={["modal-close", className].filter(Boolean).join(" ")}
      aria-label={label}
      onClick={onClick}
    >
      <IconClose />
    </Button>
  );
}

export function ModalBody({
  children,
  className,
}: {
  children: ReactNode;
  className?: string;
}) {
  return (
    <div className={["modal-body", className].filter(Boolean).join(" ")}>
      {children}
    </div>
  );
}

export function ModalFooter({
  children,
  cancelLabel = t("common:cancel"),
  onCancel,
  cancelDisabled = false,
  cancelRef,
  inert,
  fade = false,
}: {
  children: ReactNode;
  cancelLabel?: string;
  onCancel?: () => void;
  cancelDisabled?: boolean;
  /** The cancel button, to move focus to it. */
  cancelRef?: RefObject<HTMLButtonElement | null>;
  inert?: boolean;
  /** Soft edge into the body when content scrolls under the footer. */
  fade?: boolean;
}) {
  return (
    <footer
      className={["modal-footer", fade && "modal-footer--fade"]
        .filter(Boolean)
        .join(" ")}
      inert={inert}
    >
      <div className="modal-footer__start">
        {onCancel != null && (
          <Button
            ref={cancelRef}
            variant="ghost"
            size="md"
            onClick={onCancel}
            disabled={cancelDisabled}
          >
            {cancelLabel}
          </Button>
        )}
      </div>
      <div className="modal-footer__end">{children}</div>
    </footer>
  );
}
