import { act, renderHook } from "@testing-library/react";
import type { PropsWithChildren } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ThemeProvider, useTheme } from "@/components/theme-provider";
import { hostApi } from "@/lib/api/host";
import { usePanelTheme } from "@/tray-panel/usePanelTheme";

vi.mock("@/lib/api/host", () => ({
  hostApi: { setWindowTheme: vi.fn().mockResolvedValue(undefined) },
}));

const root = document.documentElement;
const initialClass = root.className;
const key = "cc-switch-theme";
const frames: FrameRequestCallback[] = [];
let media: EventTarget & { matches: boolean };

function setSystemDark(dark: boolean) {
  act(() => {
    media.matches = dark;
    media.dispatchEvent(new Event("change"));
  });
}

function paint() {
  act(() => frames.splice(0).forEach((callback) => callback(0)));
}

beforeEach(() => {
  media = Object.assign(new EventTarget(), { matches: false });
  vi.stubGlobal("matchMedia", vi.fn(() => media));
  vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) =>
    frames.push(cb),
  );
  root.className = "other";
});

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  localStorage.removeItem(key);
  localStorage.removeItem("custom-theme");
  root.className = initialClass;
  frames.length = 0;
});

it("persists the choice and keeps the native window on system across OS changes", () => {
  const { result } = renderHook(useTheme, { wrapper: ThemeProvider });
  expect(result.current.theme).toBe("system");
  expect(localStorage.getItem(key)).toBe("system");
  expect(hostApi.setWindowTheme).toHaveBeenCalledWith("system");
  expect(root).toHaveClass("other", "light", "theme-switching");
  paint();
  expect(root).toHaveClass("theme-switching");
  paint();
  expect(root).not.toHaveClass("theme-switching");

  setSystemDark(true);
  expect(root).toHaveClass("dark", "theme-switching");
  expect(root).not.toHaveClass("light");
  expect(hostApi.setWindowTheme).toHaveBeenCalledTimes(1);
  expect(localStorage.getItem(key)).toBe("system");
  paint();
  paint();
  act(() => result.current.setTheme("dark"));
  expect(root).not.toHaveClass("theme-switching");
  expect(localStorage.getItem(key)).toBe("dark");
  expect(hostApi.setWindowTheme).toHaveBeenLastCalledWith("dark");
  setSystemDark(false);
  expect(root).toHaveClass("dark");
  act(() => result.current.setTheme("system"));
  expect(root).toHaveClass("light");
  expect(hostApi.setWindowTheme).toHaveBeenLastCalledWith("system");
});

it("keeps one OS listener in system mode and cleans it up on change and unmount", () => {
  const add = vi.spyOn(media, "addEventListener");
  const remove = vi.spyOn(media, "removeEventListener");
  const { result, unmount } = renderHook(useTheme, { wrapper: ThemeProvider });
  expect(matchMedia).toHaveBeenCalledTimes(1);
  expect(matchMedia).toHaveBeenCalledWith("(prefers-color-scheme: dark)");
  expect(add).toHaveBeenCalledTimes(1);
  act(() => result.current.setTheme("light"));
  expect(remove.mock.calls).toEqual(add.mock.calls);
  setSystemDark(true);
  expect(root).toHaveClass("light");
  act(() => result.current.setTheme("system"));
  expect(root).toHaveClass("dark");
  expect(add).toHaveBeenCalledTimes(2);
  unmount();
  expect(remove.mock.calls).toEqual(add.mock.calls);
});

it("supports legacy media listeners and releases them on unmount", () => {
  const legacy = {
    matches: true,
    addListener: vi.fn(),
    removeListener: vi.fn(),
  };
  vi.stubGlobal("matchMedia", () => legacy);
  const { unmount } = renderHook(useTheme, { wrapper: ThemeProvider });
  expect(root).toHaveClass("dark");
  const [onChange] = legacy.addListener.mock.calls[0];
  act(() => {
    legacy.matches = false;
    onChange();
  });
  expect(root).toHaveClass("light");
  unmount();
  expect(legacy.removeListener).toHaveBeenCalledWith(onChange);
});

it("still applies preferences without storage or media queries", () => {
  vi.stubGlobal("matchMedia", undefined);
  const denied = () => {
    throw new Error("Storage unavailable");
  };
  vi.spyOn(Storage.prototype, "getItem").mockImplementation(denied);
  vi.spyOn(Storage.prototype, "setItem").mockImplementation(denied);
  const { result } = renderHook(useTheme, { wrapper: ThemeProvider });
  expect(result.current.theme).toBe("system");
  expect(root).toHaveClass("light");
  act(() => result.current.setTheme("dark"));
  expect(root).toHaveClass("dark");
  expect(hostApi.setWindowTheme).toHaveBeenLastCalledWith("dark");
});

it("respects custom storage, defaults and a saved system choice on remount", () => {
  localStorage.setItem(key, "light");
  localStorage.setItem("custom-theme", "invalid");
  const wrapper = ({ children }: PropsWithChildren) => (
    <ThemeProvider storageKey="custom-theme" defaultTheme="dark">
      {children}
    </ThemeProvider>
  );
  const first = renderHook(useTheme, { wrapper });
  expect(first.result.current.theme).toBe("dark");
  expect(localStorage.getItem("custom-theme")).toBe("dark");
  act(() => first.result.current.setTheme("system"));
  first.unmount();
  vi.stubGlobal("matchMedia", () => ({ matches: false }));
  const second = renderHook(useTheme, { wrapper });
  expect(second.result.current.theme).toBe("system");
  expect(localStorage.getItem(key)).toBe("light");
  expect(root).toHaveClass("light");
});

it("keeps tray appearance read-only and rechecks storage each time it is shown", () => {
  const add = vi.spyOn(media, "addEventListener");
  const remove = vi.spyOn(media, "removeEventListener");
  const { result, rerender, unmount } = renderHook(usePanelTheme, {
    initialProps: 1,
  });
  expect(result.current).toEqual({ dark: false, explicit: null });
  setSystemDark(true);
  expect(result.current).toEqual({ dark: true, explicit: null });
  expect(root).toHaveClass("dark");
  expect(localStorage.getItem(key)).toBeNull();
  localStorage.setItem(key, "light");
  act(() => {
    window.dispatchEvent(new StorageEvent("storage", { key: "unrelated" }));
  });
  expect(result.current).toEqual({ dark: true, explicit: null });
  act(() => {
    window.dispatchEvent(new StorageEvent("storage", { key }));
  });
  expect(result.current).toEqual({ dark: false, explicit: false });
  localStorage.setItem(key, "dark");
  rerender(2);
  expect(result.current).toEqual({ dark: true, explicit: true });
  setSystemDark(false);
  expect(root).toHaveClass("dark", "other");
  expect(root).not.toHaveClass("theme-switching");
  localStorage.setItem(key, "unknown");
  rerender(3);
  expect(result.current).toEqual({ dark: false, explicit: null });
  expect(localStorage.getItem(key)).toBe("unknown");
  expect(hostApi.setWindowTheme).not.toHaveBeenCalled();
  expect(frames).toHaveLength(0);
  expect(add).toHaveBeenCalledTimes(1);
  expect(remove).not.toHaveBeenCalled();
  unmount();
  expect(remove.mock.calls).toEqual(add.mock.calls);
  setSystemDark(true);
  expect(root).toHaveClass("light");
});
