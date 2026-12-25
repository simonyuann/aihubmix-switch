import { afterEach, describe, expect, it } from "vitest";
import {
  readLocalPreference,
  writeLocalPreference,
} from "@/lib/localPreferences";
import {
  readStoredApp,
  readStoredView,
  storeApp,
  storeView,
} from "@/lib/navigation";

describe("workspace preferences", () => {
  afterEach(() => localStorage.clear());

  it("distinguishes an empty preference from a missing one", () => {
    expect(readLocalPreference("test-key")).toBeNull();
    expect(writeLocalPreference("test-key", "")).toBe(true);
    expect(readLocalPreference("test-key")).toBe("");
    expect(writeLocalPreference("test-key", null)).toBe(true);
    expect(readLocalPreference("test-key")).toBeNull();
  });

  it("keeps separate app keys and defaults for both modes", () => {
    expect(readStoredApp(false)).toBe("codex");
    expect(readStoredApp(true)).toBe("claude");
    storeApp(false, "pi");
    storeApp(true, "opencode");
    expect(localStorage.getItem("aihubmix:active-tool")).toBe("pi");
    expect(localStorage.getItem("cc-switch-last-app")).toBe("opencode");
    expect(readStoredApp(false)).toBe("pi");
    expect(readStoredApp(true)).toBe("opencode");
  });

  it("restores current and legacy pages without changing the saved format", () => {
    storeView("usage");
    expect(localStorage.getItem("cc-switch-last-view")).toBe("usage");
    expect(readStoredView()).toBe("usage");
    localStorage.setItem("cc-switch-last-view", "openclawEnv");
    expect(readStoredView()).toBe("openclawConfig");
  });

  it.each(["", "unknown", "constructor", "__proto__"])(
    "ignores invalid app and view values %j",
    (value) => {
      localStorage.setItem("cc-switch-last-app", value);
      localStorage.setItem("aihubmix:active-tool", value);
      localStorage.setItem("cc-switch-last-view", value);
      expect(readStoredApp(true)).toBe("claude");
      expect(readStoredApp(false)).toBe("codex");
      expect(readStoredView()).toBe("providers");
    },
  );

  it("handles denial of the storage property itself", () => {
    const storage = Object.getOwnPropertyDescriptor(window, "localStorage")!;
    Object.defineProperty(window, "localStorage", {
      configurable: true,
      get() {
        throw new DOMException("Blocked", "SecurityError");
      },
    });
    try {
      expect(readStoredApp(false)).toBe("codex");
      expect(readStoredApp(true)).toBe("claude");
      expect(readStoredView()).toBe("providers");
      expect(writeLocalPreference("test-key", "")).toBe(false);
      storeApp(false, "pi");
      storeView("usage");
    } finally {
      Object.defineProperty(window, "localStorage", storage);
    }
  });
});
