import * as React from "react";
import * as DialogPrimitive from "@radix-ui/react-dialog";
import { ChevronLeft } from "lucide-react";
import { AppPageHeader } from "@/components/shell/AppPageHeader";
import { Button } from "@/components/ui/button";
import { DRAG_REGION_ATTR } from "@/lib/platform";
import { useUnsavedChangesTracker } from "@/lib/unsavedChanges";

/** 登记整页编辑器里的改动；`display: contents` 不影响布局 */
function UnsavedChangesScope({ children }: { children: React.ReactNode }) {
  return (
    <div className="contents" {...useUnsavedChangesTracker()}>
      {children}
    </div>
  );
}

/**
 * 整页版的 SheetContent：盖住内容区，页头带返回按钮（同 FullScreenPanel），内容随窗口铺满。
 * 配合 `<Sheet modal={false}>` 使用：侧栏和窗口拖动区照常可用；点外面不关。
 */
export const SheetPageContent = React.forwardRef<
  React.ElementRef<typeof DialogPrimitive.Content>,
  Omit<
    React.ComponentPropsWithoutRef<typeof DialogPrimitive.Content>,
    "title"
  > & {
    title: React.ReactNode;
    /** 返回按钮的无障碍名字 */
    closeLabel: string;
  }
>(({ title, closeLabel, children, ...props }, ref) => (
  <DialogPrimitive.Portal
    container={document.getElementById("content-area") ?? undefined}
  >
    <DialogPrimitive.Content
      ref={ref}
      className="absolute inset-0 z-[60] flex flex-col bg-app text-fg-1 outline-none"
      onInteractOutside={(event) => event.preventDefault()}
      {...props}
    >
      <AppPageHeader
        variant="app"
        truncateTitle
        title={
          <DialogPrimitive.Title asChild>
            <span {...DRAG_REGION_ATTR}>{title}</span>
          </DialogPrimitive.Title>
        }
        leading={
          <DialogPrimitive.Close asChild>
            <Button
              variant="quiet"
              size="icon-compact"
              className="h-8 w-8"
              aria-label={closeLabel}
            >
              <ChevronLeft className="h-4 w-4" strokeWidth={1.5} />
            </Button>
          </DialogPrimitive.Close>
        }
      />
      <UnsavedChangesScope>{children}</UnsavedChangesScope>
    </DialogPrimitive.Content>
  </DialogPrimitive.Portal>
));
SheetPageContent.displayName = "SheetPageContent";
