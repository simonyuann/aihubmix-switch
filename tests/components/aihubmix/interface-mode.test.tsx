import { act, fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vitest";
import {
  setAdvancedInterface,
  useAdvancedInterface,
} from "@/lib/interfaceMode";

function Mode() {
  const advanced = useAdvancedInterface();
  return (
    <button onClick={() => setAdvancedInterface(!advanced)}>
      {advanced ? "高级" : "简洁"}
    </button>
  );
}

beforeEach(() => localStorage.clear());

it("defaults to the simple interface and persists a user's explicit choice", () => {
  const first = render(<Mode />);
  fireEvent.click(screen.getByRole("button", { name: "简洁" }));
  expect(screen.getByRole("button", { name: "高级" })).toBeInTheDocument();
  first.unmount();
  render(<Mode />);
  expect(screen.getByRole("button", { name: "高级" })).toBeInTheDocument();
});

it("keeps unsaved changes in this window until the mode changes elsewhere", () => {
  const key = "aihubmix:advanced-interface";
  localStorage.setItem(key, "true");
  vi.stubGlobal("localStorage", {
    getItem: localStorage.getItem.bind(localStorage),
    setItem: () => {
      throw new DOMException("Full", "QuotaExceededError");
    },
  });
  try {
    render(<Mode />);
    act(() => setAdvancedInterface(false));
    expect(screen.getByRole("button", { name: "简洁" })).toBeInTheDocument();
    act(() => {
      window.dispatchEvent(new StorageEvent("storage", { key: "other" }));
    });
    expect(screen.getByRole("button", { name: "简洁" })).toBeInTheDocument();
    act(() => {
      window.dispatchEvent(new StorageEvent("storage", { key }));
    });
    expect(screen.getByRole("button", { name: "高级" })).toBeInTheDocument();
  } finally {
    vi.unstubAllGlobals();
  }
});

it("switches modes when writes succeed but cannot be read back", () => {
  vi.stubGlobal("localStorage", {
    getItem: () => {
      throw new DOMException("Blocked", "SecurityError");
    },
    setItem: vi.fn(),
  });
  try {
    render(<Mode />);
    fireEvent.click(screen.getByRole("button", { name: "简洁" }));
    expect(screen.getByRole("button", { name: "高级" })).toBeInTheDocument();
  } finally {
    vi.unstubAllGlobals();
    act(() => setAdvancedInterface(false));
  }
});
