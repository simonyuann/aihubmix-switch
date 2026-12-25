import { useLayoutEffect, useRef, type ReactNode, type RefObject } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogTitle,
} from "@/components/ui/dialog";
import { cn } from "@/lib/utils";

function dialogOpener() {
  const active = document.activeElement;
  if (!(active instanceof HTMLElement) || active === document.body) return null;

  // A menu item unmounts on selection. Keep its controlling button instead.
  const menu = active.closest('[role="menu"]');
  const label = menu?.getAttribute("aria-labelledby");
  const trigger = label ? document.getElementById(label) : null;
  return menu?.id && trigger?.getAttribute("aria-controls") === menu.id
    ? trigger
    : active;
}

function restoreDialogFocus(...targets: (HTMLElement | null | undefined)[]) {
  for (const target of targets) {
    // A successor dialog or the user may already have taken focus.
    if (document.activeElement !== document.body) return;
    if (
      target?.isConnected &&
      !target.closest('[inert], [aria-hidden="true"], :disabled')
    ) {
      target.focus({ preventScroll: true });
    }
  }
}

/** Controlled action dialog with a default maximum width of 480px. */
export function ActionDialog({
  open,
  onOpenChange,
  width = 480,
  className,
  children,
  describedBy,
  returnFocusRef,
  fallbackFocusRef,
  deferReturnFocus = false,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  width?: number;
  className?: string;
  children: ReactNode;
  /** Use DialogDescription by default, a custom ID, or null for no lead. */
  describedBy?: string | null;
  /** Use a stable target when async work can blur the opener before mount. */
  returnFocusRef?: RefObject<HTMLElement | null>;
  /** A page control to use if the original opener is no longer available. */
  fallbackFocusRef?: RefObject<HTMLElement | null>;
  /** Wait for an opener temporarily disabled by an in-flight request. */
  deferReturnFocus?: boolean;
}) {
  const pendingFocus = useRef<{
    opener: HTMLElement | null;
    parentDialog: HTMLElement | null;
    deferred: boolean;
  } | null>(null);
  useLayoutEffect(() => {
    if (!open) return;
    // Capture before the portal mounts its autoFocus controls.
    const opener = returnFocusRef?.current ?? dialogOpener();
    pendingFocus.current = {
      opener,
      // A nested confirmation can remove its row or disable all its buttons.
      parentDialog: opener?.closest<HTMLElement>('[role="dialog"]') ?? null,
      deferred: false,
    };
  }, [open, returnFocusRef]);

  useLayoutEffect(() => {
    if (open || !pendingFocus.current) return;
    if (deferReturnFocus) {
      // Start at close, before Radix's delayed autofocus event. A new focus
      // owner can disappear again before the request completes.
      const cancel = () => {
        pendingFocus.current = null;
      };
      document.addEventListener("focusin", cancel, { capture: true, once: true });
      return () => document.removeEventListener("focusin", cancel, true);
    }
    if (pendingFocus.current.deferred) {
      const { opener } = pendingFocus.current;
      pendingFocus.current = null;
      restoreDialogFocus(opener);
    }
  }, [open, deferReturnFocus]);

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      {open && (
        <DialogContent
          zIndex="alert"
          {...(describedBy !== undefined && {
            "aria-describedby": describedBy ?? undefined,
          })}
          onCloseAutoFocus={(event) => {
            event.preventDefault();
            const pending = pendingFocus.current;
            if (!pending || document.activeElement !== document.body) return;
            // The request may have finished before Radix delivers this event.
            if (deferReturnFocus && pending.opener?.matches(":disabled")) {
              pending.deferred = true;
              return;
            }
            pendingFocus.current = null;
            restoreDialogFocus(
              pending.opener,
              fallbackFocusRef?.current,
              pending.parentDialog,
            );
          }}
          style={{ maxWidth: width }}
          className={cn(
            "max-h-[calc(100vh-48px)] gap-4 rounded-dialog border-border bg-surface p-6 text-fg-1 shadow-v7-lg sm:rounded-dialog",
            className,
          )}
        >
          {children}
        </DialogContent>
      )}
    </Dialog>
  );
}

/** Cancel receives initial focus. Use danger={false} for reversible actions.
 * Put lists and other block content in details, outside the description paragraph.
 */
export function ConfirmActionDialog({
  open,
  title,
  body,
  details,
  confirmLabel,
  danger = true,
  pending = false,
  onConfirm,
  onCancel,
}: {
  open: boolean;
  title: string;
  body: ReactNode;
  details?: ReactNode;
  confirmLabel: string;
  danger?: boolean;
  pending?: boolean;
  onConfirm: () => void;
  onCancel: () => void;
}) {
  const { t } = useTranslation();
  return (
    <ActionDialog
      open={open}
      onOpenChange={(next) => {
        if (!next && !pending) onCancel();
      }}
    >
      <div className="flex flex-col gap-1.5">
        <DialogTitle className="text-section [overflow-wrap:anywhere]">
          {title}
        </DialogTitle>
        <DialogDescription className="text-body text-fg-2">
          {body}
        </DialogDescription>
      </div>
      {details}
      <div className="flex flex-wrap justify-end gap-2 pt-1">
        <Button
          type="button"
          variant="neutral"
          size="regular"
          autoFocus
          disabled={pending}
          onClick={onCancel}
        >
          {t("common.cancel")}
        </Button>
        <Button
          type="button"
          variant={danger ? "destructive" : "solid"}
          size="regular"
          disabled={pending}
          onClick={onConfirm}
        >
          {confirmLabel}
        </Button>
      </div>
    </ActionDialog>
  );
}
