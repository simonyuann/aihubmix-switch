import { act, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { CodexAuthSection } from "@/components/providers/forms/CodexConfigSections";
import { GeminiConfigSection } from "@/components/providers/forms/GeminiConfigSections";

vi.mock("@/components/JsonEditor", () => ({
  default: ({ id, darkMode }: { id: string; darkMode: boolean }) => (
    <output data-testid={id}>{darkMode ? "dark" : "light"}</output>
  ),
}));

const root = document.documentElement;
const initiallyDark = root.classList.contains("dark");

afterEach(() => {
  root.classList.toggle("dark", initiallyDark);
  vi.restoreAllMocks();
});

async function setDark(dark: boolean) {
  await act(async () => {
    root.classList.toggle("dark", dark);
  });
}

it("tracks the effective theme across editors without changing their values", async () => {
  const onChange = vi.fn();
  root.classList.add("dark");
  const first = render(<CodexAuthSection value="{}" onChange={onChange} />);
  const second = render(<GeminiConfigSection value="{}" onChange={onChange} />);
  const auth = screen.getByTestId("codexAuth");
  const config = screen.getByTestId("geminiConfig");
  expect(auth).toHaveTextContent("dark");
  expect(config).toHaveTextContent("dark");

  await setDark(false);
  expect(auth).toHaveTextContent("light");
  expect(config).toHaveTextContent("light");
  first.unmount();
  await setDark(true);
  expect(config).toHaveTextContent("dark");
  second.unmount();
  expect(onChange).not.toHaveBeenCalled();
});

it("shares one root observer until the last editor closes and resubscribes on reopen", async () => {
  const observe = vi.spyOn(MutationObserver.prototype, "observe");
  const disconnect = vi.spyOn(MutationObserver.prototype, "disconnect");
  const first = render(<CodexAuthSection value="{}" onChange={vi.fn()} />);
  const second = render(<GeminiConfigSection value="{}" onChange={vi.fn()} />);
  expect(observe).toHaveBeenCalledTimes(1);
  expect(observe).toHaveBeenCalledWith(root, {
    attributes: true,
    attributeFilter: ["class"],
  });
  first.unmount();
  expect(disconnect).not.toHaveBeenCalled();
  second.unmount();
  expect(disconnect).toHaveBeenCalledTimes(1);

  root.classList.remove("dark");
  const reopened = render(<CodexAuthSection value="{}" onChange={vi.fn()} />);
  const auth = screen.getByTestId("codexAuth");
  expect(auth).toHaveTextContent("light");
  await setDark(true);
  expect(auth).toHaveTextContent("dark");
  reopened.unmount();
  expect(disconnect).toHaveBeenCalledTimes(2);
});
