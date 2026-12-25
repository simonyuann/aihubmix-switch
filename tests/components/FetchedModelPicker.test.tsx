import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, it, vi } from "vitest";
import { ActionDialog } from "@/components/common/ActionDialog";
import { FetchedModelPicker } from "@/components/providers/forms/FetchedModelPicker";
import { DialogTitle } from "@/components/ui/dialog";
import { renderWithQueryClient } from "../utils/testQueryClient";

const title = "providerForm.modelPicker.title";

async function refreshAndDismiss(escape: boolean) {
  const user = userEvent.setup();
  const onFetch = vi.fn();
  const onApply = vi.fn();
  const picker = (isFetching: boolean) => (
    <ActionDialog open onOpenChange={vi.fn()} describedBy={null}>
      <DialogTitle>Provider</DialogTitle>
      <FetchedModelPicker
        models={[{ id: "model", ownedBy: null }]}
        configuredModelIds={[]}
        onApply={onApply}
        onFetch={onFetch}
        isFetching={isFetching}
      />
      <button>Next</button>
    </ActionDialog>
  );
  const { rerender } = renderWithQueryClient(picker(false));
  const trigger = screen.getByRole("button", { name: title });
  await user.click(trigger);
  const dialog = within(screen.getByRole("dialog", { name: title }));
  await user.click(
    dialog.getByRole("button", { name: "providerForm.modelPicker.refresh" }),
  );
  expect(onFetch).toHaveBeenCalledOnce();
  rerender(picker(true));
  if (escape) await user.keyboard("{Escape}");
  else await user.click(dialog.getByRole("button", { name: "common.cancel" }));
  expect(screen.queryByRole("dialog", { name: title })).not.toBeInTheDocument();
  expect(trigger).toBeDisabled();
  expect(onApply).not.toHaveBeenCalled();
  return { user, trigger, finish: () => rerender(picker(false)) };
}

it.each(["Escape", "Cancel"])(
  "restores focus after refresh when dismissed with %s",
  async (method) => {
    const { trigger, finish } = await refreshAndDismiss(method === "Escape");
    finish();
    await waitFor(() => expect(trigger).toHaveFocus());
    expect(screen.getByRole("dialog")).toHaveAccessibleName("Provider");
  },
);

it("does not take focus back after the user navigates away", async () => {
  const { user, finish } = await refreshAndDismiss(false);
  const next = screen.getByRole("button", { name: "Next" });
  await user.click(next);
  finish();
  expect(next).toHaveFocus();
});
