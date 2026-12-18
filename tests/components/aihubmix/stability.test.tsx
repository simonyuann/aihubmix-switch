import { vi, it, expect, afterEach } from "vitest";
import {
  renderHook,
  render,
  screen,
  fireEvent,
  act,
  cleanup,
} from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { ToolPage } from "@/components/aihubmix/ToolPage";
import { UpdateProvider, useUpdate } from "@/contexts/UpdateContext";
import { CodexPluginMarketDialog } from "@/components/aihubmix/CodexPluginMarketDialog";
import { getCodexDesktopPreferences } from "@/lib/codexDesktop";

const api = vi.hoisted(() => ({
  dispatch: vi.fn(),
  install: vi.fn(),
  uninstall: vi.fn(),
  list: vi.fn(),
  update: vi.fn(),
}));
vi.mock("@/lib/api/aihubmix", () => ({ dispatch: api.dispatch }));
vi.mock("@/lib/codexPluginMarket", () => ({
  codexMarketError: () => "failure",
  codexPluginMarket: api,
}));
vi.mock("@/lib/updater", () => ({
  UPDATE_READY_EVENT: "app-update-ready",
  checkForUpdate: async () => ({
    status: "available",
    info: { availableVersion: "2.1.0" },
  }),
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("@/lib/api/settings", () => ({
  settingsApi: { installUpdateAndRestart: api.update, getAutoUpdateStatus: async () => ({ supported: false, enabled: false, downloading: false, ready: null, routingInUse: false }) },
}));
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

it("keeps a failed update retryable, then clears a withdrawn release", async () => {
  const { result } = renderHook(() => useUpdate(), { wrapper: UpdateProvider });
  await act(async () => {
    await result.current.checkUpdate();
  });
  api.update
    .mockRejectedValueOnce(Error("offline"))
    .mockResolvedValueOnce(false);
  await act(async () => {
    await expect(result.current.installUpdate()).rejects.toThrow("offline");
  });
  expect(result.current.hasUpdate).toBe(true);
  await act(async () => {
    expect(await result.current.installUpdate()).toBe(false);
  });
  expect(result.current.hasUpdate).toBe(false);
  expect(result.current.updateInfo).toBeNull();
});

it("excludes expired and exhausted keys, including stale selections", async () => {
  const card = {
    provider: {
      id: "test",
      name: "Example",
      category: "custom",
      settingsConfig: {},
    },
    configured: false,
    selectedKeyId: 1,
    groupId: 7,
    platform: "openai",
  };
  const keys = [
    { id: 1, expiresAt: "2020-01-01T00:00:00Z" },
    { id: 2, quota: 10, quotaUsed: 10 },
    { id: 3, quota: 0, quotaUsed: 2 },
  ].map((k) => ({
    ...k,
    local: false,
    status: "active",
    groupId: 7,
    name: "sample" + k.id,
  }));
  api.dispatch.mockImplementation(async (cmd) =>
    cmd === "tool-cards"
      ? { cards: [card], currentProviderId: null }
      : cmd === "keys"
        ? keys
        : {},
  );
  render(
    <QueryClientProvider client={new QueryClient()}>
      <ToolPage app="codex" />
    </QueryClientProvider>,
  );
  fireEvent.click(await screen.findByRole("button", { name: "启动 Example" }));
  await screen.findByRole("option", { name: /sample3/ });
  expect(screen.queryByRole("option", { name: /sample[12]/ })).toBeNull();
  const start = screen.getByRole("button", { name: "保存并启动" });
  expect(start).toBeDisabled();
  fireEvent.change(screen.getByLabelText("API Key"), {
    target: { value: "3" },
  });
  expect(start).toBeEnabled();
});

it("keeps install status and warns when saving plugin activation fails", async () => {
  api.list.mockResolvedValue({
    revision: "x",
    plugins: [{ id: "example", name: "example", tags: [], installed: false }],
  });
  api.install.mockResolvedValue({ restartRequired: true });
  vi.stubGlobal("localStorage", {
    getItem: () => null,
    setItem: () => {
      throw Error("quota");
    },
  });
  render(
    <CodexPluginMarketDialog>
      <button>market</button>
    </CodexPluginMarketDialog>,
  );
  fireEvent.click(screen.getByText("market"));
  fireEvent.click(await screen.findByRole("button", { name: "安装" }));
  expect(await screen.findByRole("alert")).toHaveTextContent(
    "启用偏好保存失败",
  );
  expect(getCodexDesktopPreferences().plugins).toBe(false);
  expect(screen.getByRole("button", { name: "卸载" })).toBeEnabled();
  vi.unstubAllGlobals();
  fireEvent.click(screen.getByRole("button", { name: "重试保存" }));
  expect(getCodexDesktopPreferences().plugins).toBe(true);
  expect(api.install).toHaveBeenCalledTimes(1);
  localStorage.clear();
});

it("can uninstall a local plugin offline without offering a broken reinstall", async () => {
  api.list.mockResolvedValue({
    revision: "",
    plugins: [
      { id: "old", name: "old", tags: [], installed: true, localOnly: true },
    ],
  });
  api.uninstall.mockResolvedValue({ restartRequired: true });
  render(
    <CodexPluginMarketDialog>
      <button>market</button>
    </CodexPluginMarketDialog>,
  );
  fireEvent.click(screen.getByText("market"));
  fireEvent.click(await screen.findByRole("button", { name: "卸载" }));
  await screen.findByText(/已卸载/);
  expect(api.uninstall).toHaveBeenCalledWith("old");
  expect(screen.queryByRole("button", { name: "安装" })).toBeNull();
  expect(screen.getByRole("button", { name: "刷新列表" })).toBeEnabled();
});
