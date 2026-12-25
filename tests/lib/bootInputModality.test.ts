import { expect, it, vi } from "vitest";

const boot = vi.hoisted(() => ({
  render: vi.fn(),
  getInitError: vi.fn(),
  activity: vi.fn(),
  settings: vi.fn().mockResolvedValue({}),
}));

// Stop at the first render. Each entry must already handle keyboard input
// without requiring its feature screens or a running native window.
vi.mock("react-dom/client", () => ({
  default: { createRoot: () => ({ render: boot.render }) },
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));
vi.mock("@/App", () => ({ default: () => null }));
vi.mock("@/components/DatabaseUpgrade", () => ({ DatabaseUpgrade: () => null }));
vi.mock("@/tray-panel/TrayPanel", () => ({ TrayPanel: () => null }));
vi.mock("@/contexts/UpdateContext", () => ({ UpdateProvider: () => null }));
vi.mock("@/lib/frontendLogger", () => ({
  installGlobalErrorHandlers: vi.fn(),
  reportFrontendError: vi.fn(),
}));
vi.mock("@/lib/disableContextMenu", () => ({ disableContextMenu: vi.fn() }));
vi.mock("@/lib/interfacePrefs", () => ({ initializeInterfacePrefs: vi.fn() }));
vi.mock("@/lib/windowActivity", () => ({
  initializeWindowActivity: boot.activity,
}));
vi.mock("@/lib/api/host", () => ({
  hostApi: { getInitError: boot.getInitError },
}));
vi.mock("@/lib/query/queryClient", () => ({
  queryClient: { fetchQuery: boot.settings },
}));
vi.mock("@/i18n", () => ({
  default: {},
  i18nReady: Promise.resolve(),
  syncLanguageFromSettings: vi.fn(),
}));

it.each(["recovery", "tray", "workspace"])(
  "enables keyboard focus before rendering the %s window",
  async (entry) => {
    vi.resetModules();
    const root = document.documentElement;
    const add = vi.spyOn(window, "addEventListener");
    const press = (key: string) =>
      document.body.dispatchEvent(new KeyboardEvent("keydown", { key }));
    let tabAtRender = false;
    boot.render.mockImplementation(() => {
      press("Tab");
      tabAtRender = root.hasAttribute("data-keyboard");
    });
    boot.getInitError.mockResolvedValue(
      entry === "recovery" ? { kind: "db_version_too_new" } : null,
    );

    try {
      if (entry === "tray") await import("@/tray-panel/main");
      else await import("@/main");
      await vi.waitFor(() => expect(boot.render).toHaveBeenCalledOnce());
      expect(tabAtRender).toBe(true);
      document.body.dispatchEvent(new Event("pointerdown"));
      expect(root).not.toHaveAttribute("data-keyboard");
      press("Enter");
      expect(root).not.toHaveAttribute("data-keyboard");
      press("ArrowDown");
      expect(root).toHaveAttribute("data-keyboard");
      expect(boot.activity).toHaveBeenCalledTimes(entry === "workspace" ? 1 : 0);
      expect(boot.settings).toHaveBeenCalledTimes(entry === "workspace" ? 1 : 0);
    } finally {
      for (const [type, listener, options] of add.mock.calls) {
        if (type === "keydown" || type === "pointerdown") {
          window.removeEventListener(type, listener, options);
        }
      }
      add.mockRestore();
      delete root.dataset.keyboard;
    }
  },
);
