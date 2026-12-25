import { render, screen } from "@testing-library/react";
import { toast } from "sonner";
import { afterEach, expect, it, vi } from "vitest";
import { Toaster } from "@/components/ui/sonner";

afterEach(() => {
  vi.unstubAllGlobals();
});

it("updates visible notifications without a provider or a second OS listener", async () => {
  const matchMedia = vi.fn(() => ({ matches: false }));
  vi.stubGlobal("matchMedia", matchMedia);
  const { rerender, unmount } = render(<Toaster theme="dark" />);
  const id = toast("Saved");
  const message = await screen.findByText("Saved");
  const list = message.closest("[data-sonner-toaster]");
  expect(list).toHaveAttribute("data-sonner-theme", "dark");
  expect(list).toHaveAttribute("data-y-position", "bottom");
  expect(list).toHaveAttribute("data-x-position", "center");

  rerender(<Toaster theme="light" />);
  expect(message).toBeInTheDocument();
  expect(list).toHaveAttribute("data-sonner-theme", "light");
  expect(matchMedia).not.toHaveBeenCalled();
  unmount();
  toast.dismiss(id);
});
