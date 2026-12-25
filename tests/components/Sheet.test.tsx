import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { SheetPageContent } from "@/components/common/SheetPageContent";
import {
  Sheet,
  SheetContent,
  SheetDescription,
  SheetHeader,
  SheetTitle,
  SheetTrigger,
} from "@/components/ui/sheet";
import { WindowControlsContext } from "@/components/ui/window-chrome";

// Linux only enables page header dragging with custom window controls.
vi.mock("@/lib/platform", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/platform")>()),
  DRAG_REGION_ENABLED: false,
  DRAG_REGION_ATTR: {},
  DRAG_REGION_STYLE: {},
}));

function renderSheet(props: { dismissOnOutsideClick?: boolean } = {}) {
  const onOpenChange = vi.fn();
  render(
    <>
      <button type="button">outside</button>
      <Sheet open onOpenChange={onOpenChange}>
        <SheetContent closeLabel="close" {...props}>
          <SheetHeader>
            <SheetTitle>Drawer</SheetTitle>
            <SheetDescription>body</SheetDescription>
          </SheetHeader>
          <input aria-label="draft" />
        </SheetContent>
      </Sheet>
    </>,
  );
  return { onOpenChange };
}

/** Radix 在下一帧才开始听外部 pointerdown：先让它挂上，再点遮罩外面 */
async function clickOutside() {
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, 0));
  });
  await act(async () => {
    const target = screen.getByRole("button", {
      name: "outside",
      hidden: true,
    });
    fireEvent.pointerDown(target, { button: 0, pointerType: "mouse" });
    fireEvent.click(target);
  });
}

describe("SheetContent", () => {
  it("ignores clicks on the overlay by default so drafts aren't lost", async () => {
    const { onOpenChange } = renderSheet();
    await clickOutside();
    expect(onOpenChange).not.toHaveBeenCalled();
    expect(screen.getByRole("dialog")).toBeInTheDocument();
  });

  it("closes on an outside click only when the drawer opts in", async () => {
    const { onOpenChange } = renderSheet({ dismissOnOutsideClick: true });
    await clickOutside();
    expect(onOpenChange).toHaveBeenCalledWith(false);
  });

  it("lets the heading handle title dragging with custom Linux controls", () => {
    const page = (controls: boolean) => (
      <WindowControlsContext.Provider
        value={controls ? <button>Minimize</button> : null}
      >
        <Sheet open modal={false}>
          <SheetPageContent
            title="Editor"
            closeLabel="Go back"
            aria-describedby={undefined}
          />
        </Sheet>
      </WindowControlsContext.Provider>
    );
    const view = render(page(false));
    const heading = screen.getByRole("heading", { name: "Editor" });
    expect(heading).not.toHaveAttribute("data-tauri-drag-region");
    view.rerender(page(true));
    expect(heading).toHaveAttribute("data-tauri-drag-region");
    expect(screen.getByText("Editor")).toHaveClass("pointer-events-none");
    expect(screen.getByRole("button", { name: "Go back" })).not.toHaveAttribute(
      "data-tauri-drag-region",
    );
  });

  it("portals editor pages into the workspace and respects the Escape guard", async () => {
    const user = userEvent.setup();
    render(<main id="content-area" />);
    render(
      <Sheet modal={false}>
        <SheetTrigger>Edit</SheetTrigger>
        <SheetPageContent
          title="Editor"
          closeLabel="Go back"
          onEscapeKeyDown={(event) => event.preventDefault()}
        >
          <SheetDescription>Unsaved draft</SheetDescription>
        </SheetPageContent>
      </Sheet>,
    );
    const trigger = screen.getByRole("button", { name: "Edit" });
    await user.click(trigger);
    const editor = screen.getByRole("dialog", { name: "Editor" });
    expect(screen.getByRole("main")).toContainElement(editor);
    expect(editor).toHaveAccessibleDescription("Unsaved draft");
    const back = screen.getByRole("button", { name: "Go back" });
    expect(back).toHaveFocus();
    await user.keyboard("{Escape}");
    expect(editor).toBeInTheDocument();
    await user.keyboard("{Enter}");
    await waitFor(() => expect(trigger).toHaveFocus());
    expect(editor).not.toBeInTheDocument();
  });

  it("page mode renders a page header whose back button closes the sheet", () => {
    const onOpenChange = vi.fn();
    render(
      <Sheet open onOpenChange={onOpenChange}>
        <SheetPageContent
          title="Edit prompt"
          closeLabel="back"
          aria-describedby={undefined}
        >
          body
        </SheetPageContent>
      </Sheet>,
    );
    expect(
      screen.getByRole("dialog", { name: "Edit prompt" }),
    ).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "back" }));
    expect(onOpenChange).toHaveBeenCalledWith(false);
  });

  it("non-modal page mode leaves the rest of the window interactive", () => {
    const onOpenChange = vi.fn();
    const onOutside = vi.fn();
    render(
      <>
        <button type="button" onClick={onOutside}>
          sidebar
        </button>
        <Sheet open modal={false} onOpenChange={onOpenChange}>
          <SheetPageContent
            title="Edit MCP"
            closeLabel="back"
            aria-describedby={undefined}
          >
            body
          </SheetPageContent>
        </Sheet>
      </>,
    );
    expect(document.body.style.pointerEvents).not.toBe("none");
    fireEvent.pointerDown(screen.getByRole("button", { name: "sidebar" }));
    fireEvent.click(screen.getByRole("button", { name: "sidebar" }));
    expect(onOutside).toHaveBeenCalled();
    expect(onOpenChange).not.toHaveBeenCalled();
  });
});
