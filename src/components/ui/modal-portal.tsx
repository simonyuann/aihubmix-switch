import type { ReactElement } from "react";
import * as DialogPrimitive from "@radix-ui/react-dialog";
import { cn } from "@/lib/utils";
import { ModalDragStrip } from "./window-chrome";

export const MODAL_LAYERS = {
  base: "z-40",
  nested: "z-50",
  alert: "z-[60]",
  top: "z-[110]",
} as const;

export type ModalLayer = keyof typeof MODAL_LAYERS;

/** Keep the drag strip below the content in the same stacking layer. */
export function ModalPortal({
  layerClass,
  children,
}: {
  layerClass: (typeof MODAL_LAYERS)[ModalLayer];
  children: ReactElement;
}) {
  return (
    <DialogPrimitive.Portal>
      <DialogPrimitive.Overlay
        className={cn(
          "fixed inset-0 bg-overlay data-[state=open]:animate-in data-[state=closed]:animate-out data-[state=closed]:fade-out-0 data-[state=open]:fade-in-0",
          layerClass,
        )}
      >
        <ModalDragStrip />
      </DialogPrimitive.Overlay>
      {children}
    </DialogPrimitive.Portal>
  );
}
