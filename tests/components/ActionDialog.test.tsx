import { useState } from "react";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, it, vi } from "vitest";
import {
  ActionDialog,
  ConfirmActionDialog,
} from "@/components/common/ActionDialog";
import { DialogTitle } from "@/components/ui/dialog";

function MigrationDialog() {
  const [confirm, setConfirm] = useState(false);
  const [moving, setMoving] = useState(false);
  return (
    <>
      <ActionDialog open describedBy={null} onOpenChange={vi.fn()}>
        <DialogTitle>Storage</DialogTitle>
        <button disabled={moving} onClick={() => setConfirm(true)}>
          Move
        </button>
        <button>Sync</button>
      </ActionDialog>
      <ConfirmActionDialog
        open={confirm}
        title="Confirm move"
        body="Move installed skills"
        confirmLabel="Continue"
        onCancel={() => setConfirm(false)}
        onConfirm={() => {
          setMoving(true);
          setConfirm(false);
        }}
      />
    </>
  );
}

it("keeps keyboard navigation in the parent while the opener is disabled", async () => {
  const user = userEvent.setup();
  render(<MigrationDialog />);
  const parent = screen.getByRole("dialog", { name: "Storage" });
  const move = screen.getByRole("button", { name: "Move" });
  await user.click(move);
  await user.click(screen.getByRole("button", { name: "Continue" }));
  expect(move).toBeDisabled();
  await waitFor(() => expect(parent).toHaveFocus());
  await user.tab();
  expect(screen.getByRole("button", { name: "Sync" })).toHaveFocus();
});
