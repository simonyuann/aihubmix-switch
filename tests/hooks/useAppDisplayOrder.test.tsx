import { act, renderHook, waitFor } from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { APP_IDS } from "@/config/appSpecs";
import { TOOL_NAMES } from "@/config/cliTools";
import type { ToolVersion } from "@/lib/api/settings";
import { createTestQueryClient } from "../utils/testQueryClient";

const mocks = vi.hoisted(() => ({
  listToolInstallations: vi.fn(),
  getToolVersions: vi.fn(),
}));

vi.mock("@tauri-apps/api/core", () => ({ isTauri: () => true }));
vi.mock("@/lib/api", () => ({
  settingsApi: {
    ...mocks,
    getConfigStatus: async () => ({ exists: false, path: "" }),
    isDesktopAppInstalled: async () => false,
    getAgyDesktopStatus: async () => ({ supported: false, installed: false }),
    getDshDesktopStatus: async () => ({ supported: false, installed: false }),
  },
}));
vi.mock("@/lib/api/providers", () => ({
  providersApi: {
    getClaudeDesktopStatus: async () => ({
      supported: false,
      installed: false,
    }),
  },
}));

function version(name: string, installed = false): ToolVersion {
  return {
    name,
    version: installed ? "1.0.0" : null,
    latest_version: null,
    error: null,
    installed_but_broken: false,
    env_type: name === "codex" ? "wsl" : "macos",
    wsl_distro: name === "codex" ? "Ubuntu" : null,
    update_blocked_by_node: null,
  };
}

const windowsCodex = {
  tool: "codex",
  installs: [
    { path: "C:/npm/codex.cmd", source: "npm", is_path_default: true },
  ],
};

beforeEach(() => {
  localStorage.removeItem("cc-switch-cache:installed-apps");
  vi.resetModules();
  mocks.getToolVersions.mockReset();
  mocks.listToolInstallations
    .mockReset()
    .mockImplementation(async (tools: string[]) =>
      tools.map((tool) => ({ tool, installs: [], is_wsl: tool === "codex" })),
    );
});

describe("installed app cache", () => {
  const key = "cc-switch-cache:installed-apps";
  const installed = Object.fromEntries(
    APP_IDS.map((app) => [app, app === "codex"]),
  );
  const missing = { ...installed, codex: false };

  async function mountOrder() {
    const { useAppDisplayOrder } = await import("@/hooks/useAppDisplayOrder");
    const client = createTestQueryClient();
    const view = renderHook(
      () => useAppDisplayOrder({ appOrder: ["claude", "codex"] }),
      {
        wrapper: ({ children }) => (
          <QueryClientProvider client={client}>{children}</QueryClientProvider>
        ),
      },
    );
    await act(async () => {});
    return view;
  }

  it.each(["quota", "blocked", "silent"])(
    "keeps the latest result for mounted and reopened views under %s restrictions",
    async (mode) => {
      const { writeInstalledAppsCache } = await import(
        "@/hooks/useAppDisplayOrder"
      );
      const denied = () => {
        throw new DOMException("Storage unavailable");
      };
      let readsBlocked = mode === "blocked";
      vi.stubGlobal("localStorage", {
        getItem: () => (readsBlocked ? denied() : JSON.stringify(missing)),
        setItem: mode === "silent" ? vi.fn() : denied,
      });
      try {
        const first = await mountOrder();
        act(() => writeInstalledAppsCache(installed));
        expect(first.result.current.installedApps).toEqual(["codex"]);
        first.unmount();
        const second = await mountOrder();
        expect(second.result.current.installedApps).toEqual(["codex"]);
        readsBlocked = false;
        second.rerender();
        expect(second.result.current.installedApps).toEqual(["codex"]);
        act(() => writeInstalledAppsCache(missing));
        expect(second.result.current.installedApps).toEqual([]);
      } finally {
        vi.unstubAllGlobals();
      }
    },
  );

  it("retries the same resolved result after writes recover", async () => {
    mocks.listToolInstallations.mockImplementation(async (tools: string[]) =>
      tools.map((tool) => ({ tool, installs: [] })),
    );
    const blocked = vi.fn(() => {
      throw new DOMException("Full", "QuotaExceededError");
    });
    vi.stubGlobal("localStorage", { getItem: () => null, setItem: blocked });
    try {
      const view = await mountOrder();
      await waitFor(() => expect(blocked).toHaveBeenCalled());
      vi.unstubAllGlobals();
      view.rerender();
      expect(JSON.parse(localStorage.getItem(key)!)).toEqual(missing);
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("ignores non-boolean flags and observes subsequent replacement and removal", async () => {
    localStorage.setItem(key, JSON.stringify({ ...missing, codex: "false" }));
    const view = await mountOrder();
    expect(view.result.current.hasInstalledGrouping).toBe(false);
    localStorage.setItem(key, JSON.stringify(installed));
    view.rerender();
    expect(view.result.current.installedApps).toEqual(["codex"]);
    localStorage.removeItem(key);
    view.rerender();
    expect(view.result.current.hasInstalledGrouping).toBe(false);
  });
});

describe("useAppDisplayOrder during asynchronous probes", () => {
  it("ignores Windows paths for WSL in cards and the install dialog", async () => {
    const { isToolPresent, resolveCliInstalledStatus } = await import(
      "@/hooks/useAppDisplayOrder"
    );
    const check = (info: ToolVersion, expected: boolean) => {
      expect(isToolPresent(info, windowsCodex)).toBe(expected);
      expect(
        resolveCliInstalledStatus("codex", {
          toolVersionByName: new Map([["codex", info]]),
          overviews: { codex: windowsCodex },
          installReports: { codex: windowsCodex },
        }),
      ).toBe(expected);
    };
    const missing = version("codex");
    check(missing, false);
    check(version("codex", true), true);
    check({ ...missing, installed_but_broken: true }, true);
    check({ ...missing, env_type: "windows", wsl_distro: null }, true);
  });

  it.each([true, false])(
    "preserves unknown WSL status after another tool returns (cached: %s)",
    async (cached) => {
      const { useAppDisplayOrder, writeInstalledAppsCache } = await import(
        "@/hooks/useAppDisplayOrder"
      );
      const { checkToolUpdatesInBackground } = await import(
        "@/hooks/useToolInstallState"
      );
      mocks.listToolInstallations.mockImplementation(async (tools: string[]) =>
        tools.map((tool) =>
          tool === "codex"
            ? { ...windowsCodex, is_wsl: true }
            : { tool, installs: [], is_wsl: false },
        ),
      );
      if (cached) {
        writeInstalledAppsCache(
          Object.fromEntries(APP_IDS.map((app) => [app, app === "codex"])),
        );
      }
      const replies = new Map<string, (data: ToolVersion[]) => void>();
      mocks.getToolVersions.mockImplementation(
        (tools: string[]) =>
          new Promise<ToolVersion[]>((resolve) =>
            replies.set(tools[0], resolve),
          ),
      );
      const client = createTestQueryClient();
      const view = renderHook(
        () =>
          useAppDisplayOrder({ appOrder: ["claude", "codex"], language: "en" }),
        {
          wrapper: ({ children }) => (
            <QueryClientProvider client={client}>
              {children}
            </QueryClientProvider>
          ),
        },
      );
      await waitFor(() => {
        expect(client.getQueryData(["agy-desktop-status"])).toBeDefined();
        expect(client.getQueryData(["dsh-desktop-status"])).toBeDefined();
      });
      const originalCache = localStorage.getItem(
        "cc-switch-cache:installed-apps",
      );
      let done!: Promise<void>;
      await act(async () => {
        done = checkToolUpdatesInBackground();
        replies.get("claude")!([version("claude")]);
      });
      const pendingOrder = view.result.current;
      const pendingCache = localStorage.getItem(
        "cc-switch-cache:installed-apps",
      );
      await act(async () => {
        for (const name of TOOL_NAMES) {
          if (name !== "claude") replies.get(name)!([version(name)]);
        }
        await done;
      });

      expect(pendingCache).toBe(originalCache);
      expect(pendingOrder.hasInstalledGrouping).toBe(cached);
      if (cached) expect(pendingOrder.installedApps).toEqual(["codex"]);
      // A completed negative probe is authoritative, even when the old cache says installed.
      expect(view.result.current.hasInstalledGrouping).toBe(true);
      expect(view.result.current.notInstalledApps).toContain("codex");
      expect(
        JSON.parse(localStorage.getItem("cc-switch-cache:installed-apps")!)
          .codex,
      ).toBe(false);
    },
  );
});
