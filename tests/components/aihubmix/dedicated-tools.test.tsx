import {
  QueryClient,
  QueryClientProvider,
  onlineManager,
} from "@tanstack/react-query";
import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
const mocks = vi.hoisted(() => ({ dispatch: vi.fn(), imagegenGuide: vi.fn() }));
vi.mock("@/lib/api/aihubmix", () => ({ dispatch: mocks.dispatch }));
vi.mock("@tauri-apps/api/core", async (importOriginal) => {
  const original =
    await importOriginal<typeof import("@tauri-apps/api/core")>();
  return {
    ...original,
    invoke: (
      command: string,
      ...args: Parameters<typeof original.invoke> extends [
        string,
        ...infer Rest,
      ]
        ? Rest
        : never
    ) =>
      command === "codex_imagegen_guide"
        ? mocks.imagegenGuide()
        : original.invoke(command, ...args),
  };
});
import { proxyApi } from "@/lib/api/proxy";
import type { ProxyStatus } from "@/types/proxy";
import { ToolPage } from "@/components/aihubmix/ToolPage";
import { ApplyApiDialog } from "@/components/aihubmix/ApplyApiDialog";
const official = {
  provider: {
    id: "codex-official",
    name: "OpenAI Official",
    category: "official",
    settingsConfig: { auth: {}, config: "" },
  },
  configured: true,
  keyMasked: "",
};
const service = {
  provider: {
    id: "aihubmix-codex-account-1-service-7",
    name: "AIHubMix · OpenAI",
    category: "custom",
    websiteUrl: "https://csmy.fun:23457",
    settingsConfig: { auth: { OPENAI_API_KEY: "***" }, config: "" },
  },
  configured: false,
  keyMasked: "",
  groupId: 7,
  platform: "openai",
  selectedKeyId: null,
};
const keys = [
  {
    id: 10,
    name: "OpenAI Key",
    keyMasked: "sk-••••open",
    groupId: 7,
    status: "active",
    local: false,
  },
  {
    id: 20,
    name: "DeepSeek Key",
    keyMasked: "sk-••••deep",
    groupId: 8,
    status: "active",
    local: false,
  },
  {
    id: 21,
    name: "已禁用 Key",
    keyMasked: "sk-••••off",
    groupId: 7,
    status: "disabled",
    local: false,
  },
];
function wrap(node: React.ReactNode) {
  return render(
    <QueryClientProvider
      client={
        new QueryClient({ defaultOptions: { queries: { retry: false } } })
      }
    >
      {node}
    </QueryClientProvider>,
  );
}
async function openGroupActions() {
  const trigger = await screen.findByRole("button", {
    name: "AIHubMix · OpenAI 更多操作",
  });
  fireEvent.keyDown(trigger, { key: "ArrowDown" });
  await screen.findByRole("menu");
  return trigger;
}
beforeEach(() => {
  vi.clearAllMocks();
  mocks.imagegenGuide.mockResolvedValue({ status: "unavailable" });
  mocks.dispatch.mockImplementation((command) =>
    Promise.resolve(
      command === "tool-cards"
        ? { cards: [official, service], currentProviderId: null }
        : command === "keys"
          ? keys
          : {},
    ),
  );
});
describe("Codex connection on the simple home", () => {
  const active = { ...service, configured: true, imageModel: null };
  const other = {
    ...service,
    groupId: 8,
    provider: { ...service.provider, id: "other", name: "Another group" },
  };
  const local = () => screen.getByRole("button", { name: "本地加速" });
  const direct = () => screen.getByRole("button", { name: "Codex 直连" });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  it.each([
    ["claude", active.provider.id, "已配置直连"],
    ["codex", active.provider.id, "连接异常"],
    ["claude", other.provider.id, "连接异常"],
  ])(
    "checks the actual proxy target %s and direct provider %s",
    async (target, directProviderId, expected) => {
      vi.spyOn(proxyApi, "getAppMode").mockResolvedValue({
        mode: "direct",
        attached: false,
        routeProviderId: null,
        directProviderId,
      });
      vi.spyOn(proxyApi, "getProxyStatus").mockResolvedValue({
        running: true,
        active_targets: [
          {
            app_type: target,
            provider_id: active.provider.id,
            provider_name: active.provider.name,
          },
        ],
      } as ProxyStatus);
      mocks.dispatch.mockResolvedValue({
        cards: [{ ...active, imageModel: "gpt-image-1" }],
        currentProviderId: active.provider.id,
        codexDirect: true,
      });
      wrap(<ToolPage app="codex" simple />);
      await screen.findByText(expected);
      expect(direct()).toHaveAttribute(
        "aria-pressed",
        String(expected === "已配置直连"),
      );
      expect(screen.queryByRole("combobox", { name: "生图模型" })).toBeNull();
      expect(mocks.dispatch).not.toHaveBeenCalledWith(
        "tool-image-models",
        expect.anything(),
      );
    },
  );

  it.each([
    ["codex", false],
    ["claude", true],
  ] as const)(
    "hides connection controls on %s with simple=%s",
    async (app, simple) => {
      mocks.dispatch.mockResolvedValue({ cards: [], currentProviderId: null });
      wrap(<ToolPage app={app} simple={simple} />);
      await screen.findByRole("button", { name: "添加分组" });
      expect(
        screen.queryByRole("group", { name: "Codex 连接方式" }),
      ).toBeNull();
    },
  );

  it("changes only the current group and refreshes its actual mode in both directions", async () => {
    let useDirect = false;
    vi.spyOn(proxyApi, "getAppMode").mockImplementation(async () => ({
      mode: useDirect ? "direct" : "route",
      attached: !useDirect,
      routeProviderId: active.provider.id,
      directProviderId: useDirect ? active.provider.id : official.provider.id,
    }));
    vi.spyOn(proxyApi, "getProxyStatus").mockImplementation(
      async () => ({ running: !useDirect }) as ProxyStatus,
    );
    mocks.dispatch.mockImplementation(async (command, payload) => {
      if (command === "tool-cards")
        return {
          cards: [other, active],
          currentProviderId: active.provider.id,
          codexDirect: useDirect,
        };
      if (command === "set-codex-connection") {
        useDirect = payload.direct;
        return { restartRequired: true };
      }
      throw new Error("Unexpected command");
    });
    wrap(<ToolPage app="codex" simple />);
    await screen.findByText("路由已接通");
    expect(local()).toHaveAttribute("aria-pressed", "true");
    const hint = screen.getByText(/本地加速需要 AIHub Switch 在后台运行/);
    expect(hint).toHaveTextContent("最小化窗口");
    expect(hint).toHaveTextContent("关闭时最小化到托盘");
    expect(hint).toHaveTextContent("压缩和分片");
    expect(hint).toHaveTextContent("完全退出前请先切换直连并重启 Codex");
    expect(screen.getByRole("combobox", { name: "生图模型" })).toBeVisible();
    fireEvent.click(direct());
    expect(mocks.dispatch).toHaveBeenCalledWith("set-codex-connection", {
      app: "codex",
      direct: true,
      providerId: active.provider.id,
    });
    await screen.findByText("请重启 Codex，使新的连接模式生效。");
    expect(direct()).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByText("已配置直连")).toBeVisible();
    const directHint = screen.getByText(/Codex 自身网络/);
    expect(directHint).toHaveTextContent("切换到直连并重启 Codex 后");
    expect(directHint).toHaveTextContent("自定义生图模型");
    expect(directHint).toHaveTextContent(
      "分组 API Key 会写入本机 Codex 配置，请勿分享配置文件。",
    );
    expect(screen.queryByText("连接异常")).toBeNull();
    expect(screen.queryByRole("button", { name: "重新连接" })).toBeNull();
    expect(screen.queryByRole("combobox", { name: "生图模型" })).toBeNull();
    fireEvent.click(local());
    await screen.findByText("路由已接通");
    await screen.findByText("请重启 Codex，使新的连接模式生效。");
    expect(mocks.dispatch).toHaveBeenCalledWith("set-codex-connection", {
      app: "codex",
      direct: false,
      providerId: active.provider.id,
    });
    // Switching twice uses local state. Only opening the page needs the
    // network-backed list of groups and keys.
    expect(
      mocks.dispatch.mock.calls.filter(([cmd]) => cmd === "tool-cards"),
    ).toHaveLength(1);
    expect(screen.getByRole("combobox", { name: "生图模型" })).toBeVisible();
    expect(mocks.dispatch).not.toHaveBeenCalledWith(
      "start-tool-card",
      expect.anything(),
    );
  });

  it.each([false, true])(
    "reconnects only the bound local route without remote lookups, rejected=%s",
    async (rejected) => {
      let attached = false;
      vi.spyOn(proxyApi, "getAppMode").mockImplementation(async () => ({
        mode: "route",
        attached,
        routeProviderId: active.provider.id,
        directProviderId: official.provider.id,
      }));
      vi.spyOn(proxyApi, "getProxyStatus").mockImplementation(
        async () => ({ running: attached }) as ProxyStatus,
      );
      const bound = {
        ...service,
        configured: !rejected,
        verificationPending: true,
        selectedKeyId: 10,
      };
      mocks.dispatch.mockImplementation(async (command) => {
        if (command === "tool-cards")
          return {
            cards: [other, bound],
            currentProviderId: bound.provider.id,
            codexDirect: false,
          };
        if (command === "set-codex-connection") {
          if (rejected) throw "当前分组的 API Key 不可用，请先重新设置";
          attached = true;
          return { restartRequired: true };
        }
        throw new Error("Unexpected command");
      });
      wrap(<ToolPage app="codex" simple />);
      const retry = await screen.findByRole("button", { name: "重新连接" });
      expect(local()).toHaveAttribute("aria-pressed", "true");
      mocks.dispatch.mockClear();
      fireEvent.click(retry);
      if (rejected) {
        expect(await screen.findByRole("alert")).toHaveTextContent(
          "当前分组的 API Key 不可用",
        );
        await waitFor(() => expect(retry).toBeEnabled());
        expect(screen.getByText("连接异常")).toBeVisible();
        expect(screen.queryByText(/请重启 Codex/)).toBeNull();
      } else {
        await screen.findByText("路由已接通");
        await screen.findByText("请重启 Codex，使新的连接模式生效。");
      }
      expect(mocks.dispatch.mock.calls).toEqual([
        [
          "set-codex-connection",
          { app: "codex", direct: false, providerId: bound.provider.id },
        ],
      ]);
    },
  );

  it.each([
    ["route", false, true],
    ["route", true, false],
    ["stack", true, true],
    ["direct", true, true],
  ] as const)(
    "keeps normal activation for %s with configured=%s and matching route=%s",
    async (mode, configured, matches) => {
      vi.spyOn(proxyApi, "getAppMode").mockResolvedValue({
        mode,
        attached: false,
        routeProviderId: matches ? active.provider.id : other.provider.id,
        directProviderId: official.provider.id,
      });
      vi.spyOn(proxyApi, "getProxyStatus").mockResolvedValue({
        running: false,
      } as ProxyStatus);
      mocks.dispatch.mockResolvedValue({
        cards: [{ ...service, configured }],
        currentProviderId: service.provider.id,
      });
      wrap(<ToolPage app="codex" simple />);
      fireEvent.click(await screen.findByRole("button", { name: "重新连接" }));
      await screen.findByText(/请重启 Codex，使配置生效/);
      expect(mocks.dispatch).toHaveBeenCalledWith("start-tool-card", {
        app: "codex",
        providerId: service.provider.id,
      });
      expect(mocks.dispatch).not.toHaveBeenCalledWith(
        "set-codex-connection",
        expect.anything(),
      );
    },
  );

  it("defaults legacy data to local and saves a preference without activating any group", async () => {
    let finish!: () => void;
    const pending = new Promise<void>((resolve) => (finish = resolve));
    let codexDirect: boolean | undefined;
    mocks.dispatch.mockImplementation(async (command) => {
      if (command === "tool-cards")
        return { cards: [service], currentProviderId: null, codexDirect };
      if (command === "set-codex-connection") {
        await pending;
        codexDirect = true;
        return { restartRequired: false };
      }
      return {};
    });
    wrap(<ToolPage app="codex" simple />);
    const activate = await screen.findByRole("button", {
      name: "切换到 AIHubMix · OpenAI",
    });
    expect(local()).toHaveAttribute("aria-pressed", "true");
    fireEvent.click(local());
    fireEvent.click(direct());
    expect(direct()).toBeDisabled();
    expect(activate).toBeDisabled();
    fireEvent.click(direct());
    expect(
      mocks.dispatch.mock.calls.filter(
        ([cmd]) => cmd === "set-codex-connection",
      ),
    ).toEqual([
      [
        "set-codex-connection",
        { app: "codex", direct: true, providerId: null },
      ],
    ]);
    await act(async () => finish());
    await screen.findByText(/下次启用分组时生效/);
    expect(direct()).toHaveAttribute("aria-pressed", "true");
    expect(screen.queryByText(/请重启 Codex/)).toBeNull();
    expect(mocks.dispatch).not.toHaveBeenCalledWith(
      "start-tool-card",
      expect.anything(),
    );
    fireEvent.click(activate);
    expect(mocks.dispatch).toHaveBeenCalledWith("start-tool-card", {
      app: "codex",
      providerId: service.provider.id,
    });
    await screen.findByText(/请重启 Codex/);
  });

  it.each([
    ["route", "当前分组需要协议转换，无法直连。", "路由已接通"],
    ["stack", "请先退出聚合模式。", "聚合已接通"],
    [
      "route",
      "tunnel error 10061 https://example.invalid/private",
      "路由已接通",
    ],
  ] as const)(
    "retains %s on rejection and never reports success",
    async (mode, reason, label) => {
      vi.spyOn(proxyApi, "getAppMode").mockResolvedValue({
        mode,
        attached: true,
        routeProviderId: active.provider.id,
        directProviderId: official.provider.id,
      });
      vi.spyOn(proxyApi, "getProxyStatus").mockResolvedValue({
        running: true,
      } as ProxyStatus);
      mocks.dispatch.mockImplementation(async (command) => {
        if (command === "set-codex-connection") throw reason;
        return {
          cards: [active],
          currentProviderId: active.provider.id,
          codexDirect: true,
        };
      });
      wrap(<ToolPage app="codex" simple />);
      await screen.findByText(label);
      expect(local()).toHaveAttribute("aria-pressed", "true");
      expect(screen.queryByText("已配置直连")).toBeNull();
      fireEvent.click(direct());
      expect(await screen.findByRole("alert")).toHaveTextContent(
        reason.startsWith("tunnel") ? "未能更改 Codex 连接方式" : reason,
      );
      expect(screen.queryByText(/example.invalid/)).toBeNull();
      await waitFor(() => expect(direct()).toBeEnabled());
      expect(screen.getByText(label)).toBeVisible();
      expect(screen.queryByText(/请重启 Codex|连接偏好已保存/)).toBeNull();
    },
  );
});

describe("dedicated service cards", () => {
  it.each([
    {
      mode: "route",
      attached: true,
      running: true,
      matches: true,
      expected: "路由已接通",
    },
    {
      mode: "stack",
      attached: true,
      running: true,
      matches: true,
      expected: "聚合已接通",
    },
    {
      mode: "route",
      attached: false,
      running: true,
      matches: true,
      expected: "连接异常",
    },
    {
      mode: "direct",
      attached: false,
      running: true,
      matches: true,
      expected: "连接异常",
    },
    {
      mode: "route",
      attached: true,
      running: true,
      matches: false,
      expected: "连接异常",
    },
    {
      mode: "route",
      attached: true,
      running: false,
      matches: true,
      expected: "连接异常",
    },
  ] as const)(
    "reports $expected for $mode with attached=$attached running=$running matches=$matches",
    async ({ mode, attached, running, matches, expected }) => {
      const readMode = vi.spyOn(proxyApi, "getAppMode").mockResolvedValue({
        mode,
        attached,
        routeProviderId: matches ? service.provider.id : "another",
        directProviderId: official.provider.id,
      });
      const readProxy = vi
        .spyOn(proxyApi, "getProxyStatus")
        .mockResolvedValue({ running } as ProxyStatus);
      mocks.dispatch.mockResolvedValue({
        cards: [service],
        currentProviderId: service.provider.id,
      });
      try {
        wrap(<ToolPage app="codex" simple />);
        expect(await screen.findByText(expected)).toBeVisible();
        expect(!!screen.queryByRole("button", { name: "重新连接" })).toBe(
          expected === "连接异常",
        );
        if (expected === "连接异常")
          expect(screen.queryByText("路由已接通")).toBeNull();
      } finally {
        readMode.mockRestore();
        readProxy.mockRestore();
      }
    },
  );

  it("does not mark a selected group connected when local status cannot be read", async () => {
    const mode = vi
      .spyOn(proxyApi, "getAppMode")
      .mockRejectedValue(new Error("unavailable"));
    mocks.dispatch.mockResolvedValue({
      cards: [service],
      currentProviderId: service.provider.id,
    });
    try {
      wrap(<ToolPage app="codex" simple />);
      await screen.findByRole("button", { name: "刷新状态" });
      expect(screen.getByText("已选中")).toBeVisible();
      expect(screen.queryByText("路由已接通")).toBeNull();
    } finally {
      mode.mockRestore();
    }
  });

  it("can refresh a failed mode read after startup without switching providers", async () => {
    const read = vi
      .spyOn(proxyApi, "getAppMode")
      .mockRejectedValueOnce(new Error("unavailable"))
      .mockResolvedValue({
        mode: "direct",
        attached: false,
        routeProviderId: service.provider.id,
        directProviderId: official.provider.id,
      });
    mocks.dispatch.mockResolvedValue({
      cards: [official, service],
      currentProviderId: official.provider.id,
    });
    try {
      wrap(
        <ToolPage
          app="codex"
          simple
          startupFailure={{
            appType: "codex",
            stack: false,
            error: "private detail",
          }}
        />,
      );
      fireEvent.click(await screen.findByRole("button", { name: "刷新状态" }));
      expect(
        await screen.findByRole("button", { name: "重新连接" }),
      ).toBeEnabled();
      expect(mocks.dispatch).not.toHaveBeenCalledWith(
        "start-tool-card",
        expect.anything(),
      );
    } finally {
      read.mockRestore();
    }
  });

  it("reads local proxy state even while the device is offline", async () => {
    const wasOnline = onlineManager.isOnline();
    const read = vi.spyOn(proxyApi, "getAppMode").mockResolvedValue({
      mode: "route",
      attached: true,
      routeProviderId: service.provider.id,
      directProviderId: official.provider.id,
    });
    const status = vi
      .spyOn(proxyApi, "getProxyStatus")
      .mockResolvedValue({ running: false } as ProxyStatus);
    mocks.dispatch.mockResolvedValue({
      cards: [service],
      currentProviderId: service.provider.id,
    });
    onlineManager.setOnline(false);
    try {
      wrap(<ToolPage app="codex" simple />);
      expect(await screen.findByText("连接异常")).toBeVisible();
      expect(screen.queryByText("路由已接通")).toBeNull();
    } finally {
      onlineManager.setOnline(wasOnline);
      status.mockRestore();
      read.mockRestore();
    }
  });

  it("uses the platform group activation command when other providers are disabled", async () => {
    const mode = vi.spyOn(proxyApi, "getAppMode").mockResolvedValue({
      mode: "direct",
      attached: false,
      routeProviderId: service.provider.id,
      directProviderId: official.provider.id,
    });
    const restrictedCommand = vi.spyOn(proxyApi, "setProxyTakeoverForApp");
    mocks.dispatch.mockResolvedValue({
      cards: [official, service],
      currentProviderId: official.provider.id,
    });
    try {
      wrap(
        <ToolPage
          app="codex"
          simple
          startupFailure={{ appType: "codex", stack: false, error: "failure" }}
        />,
      );
      fireEvent.click(await screen.findByRole("button", { name: "重新连接" }));
      await waitFor(() =>
        expect(mocks.dispatch).toHaveBeenCalledWith("start-tool-card", {
          app: "codex",
          providerId: service.provider.id,
        }),
      );
      expect(restrictedCommand).not.toHaveBeenCalled();
    } finally {
      restrictedCommand.mockRestore();
      mode.mockRestore();
    }
  });

  it("restores the remembered route after a startup fallback instead of starting the official card", async () => {
    const read = vi.spyOn(proxyApi, "getAppMode").mockResolvedValue({
      mode: "direct",
      attached: false,
      routeProviderId: service.provider.id,
      directProviderId: official.provider.id,
    });
    const retry = vi
      .spyOn(proxyApi, "setProxyTakeoverForApp")
      .mockResolvedValue();
    const dismiss = vi.fn();
    mocks.dispatch.mockResolvedValue({
      cards: [official, service],
      currentProviderId: official.provider.id,
    });
    try {
      wrap(
        <ToolPage
          app="codex"
          simple
          otherProviders
          startupFailure={{
            appType: "codex",
            stack: true,
            error: "raw private diagnostic",
          }}
          onDismissStartupFailure={dismiss}
        />,
      );
      await screen.findByText("当前为官方配置");
      expect(screen.queryByText(/raw private/)).toBeNull();
      fireEvent.click(await screen.findByRole("button", { name: "重新连接" }));
      await waitFor(() =>
        expect(retry).toHaveBeenCalledWith(
          "codex",
          true,
          true,
          service.provider.id,
        ),
      );
      await waitFor(() => expect(dismiss).toHaveBeenCalledOnce());
      expect(mocks.dispatch).not.toHaveBeenCalledWith(
        "start-tool-card",
        expect.anything(),
      );
    } finally {
      retry.mockRestore();
      read.mockRestore();
    }
  });

  it("selects an image model from the active group on the home page and restores the gateway default", async () => {
    Element.prototype.scrollIntoView ??= vi.fn();
    let selected: string | null = null;
    const other = {
      ...service,
      provider: { ...service.provider, id: "another-group" },
      groupId: 8,
      imageModel: "gpt-image-1",
    };
    mocks.dispatch.mockImplementation(async (command, payload) => {
      if (command === "tool-cards")
        return {
          cards: [
            { ...service, configured: true, imageModel: selected },
            other,
          ],
          currentProviderId: service.provider.id,
        };
      if (command === "tool-image-models")
        return [{ id: "gpt-image-2.6-sunburst", name: "2.6 Sunburst" }];
      if (command === "set-tool-image-model") {
        expect(payload).toMatchObject({
          app: "codex",
          groupId: 7,
          providerId: service.provider.id,
        });
        selected = payload.model;
        return { model: selected, restartRequired: true };
      }
      return {};
    });
    wrap(<ToolPage app="codex" simple />);
    const picker = await screen.findByRole("combobox", { name: "生图模型" });
    expect(picker).toHaveTextContent("跟随网关");
    fireEvent.keyDown(picker, { key: "ArrowDown" });
    fireEvent.click(
      await screen.findByRole("option", { name: "2.6 Sunburst" }),
    );
    await waitFor(() => expect(picker).toHaveTextContent("2.6 Sunburst"));
    expect(
      await screen.findByText(/请重启 Codex，使连接设置生效/),
    ).toBeInTheDocument();
    await waitFor(() => expect(picker).toBeEnabled());
    fireEvent.keyDown(picker, { key: "ArrowDown" });
    fireEvent.click(await screen.findByRole("option", { name: /跟随网关/ }));
    await waitFor(() => expect(picker).toHaveTextContent("跟随网关"));
    expect(selected).toBeNull();
  });
  it("keeps image settings in place and only loads the catalog when the picker opens", async () => {
    Element.prototype.scrollIntoView ??= vi.fn();
    mocks.dispatch.mockImplementation(async (command) => {
      if (command === "tool-cards")
        return {
          cards: [{ ...service, configured: true, imageModel: null }],
          currentProviderId: service.provider.id,
        };
      return [];
    });
    wrap(<ToolPage app="codex" simple />);
    const picker = await screen.findByRole("combobox", { name: "生图模型" });
    const row = picker.closest("article")!;
    fireEvent.pointerEnter(row);
    fireEvent.pointerLeave(row);
    expect(row).not.toHaveAttribute("data-expanded");
    expect(picker).toBeVisible();
    expect(
      mocks.dispatch.mock.calls.some(([cmd]) => cmd === "tool-image-models"),
    ).toBe(false);
    fireEvent.keyDown(picker, { key: "ArrowDown" });
    const option = await screen.findByRole("option", { name: /跟随网关/ });
    expect(row.contains(option)).toBe(false);
    fireEvent.pointerLeave(row);
    fireEvent.click(option);
    await waitFor(() => expect(screen.queryByRole("listbox")).toBeNull());
    expect(screen.getByRole("combobox", { name: "生图模型" })).toBe(picker);
  });
  it("refreshes the active group's image models on every open and selects a newly available model", async () => {
    Element.prototype.scrollIntoView ??= vi.fn();
    const saved = { id: "gpt-image-2.6-sunburst", name: "2.6 Sunburst" };
    const retired = { id: "gpt-image-2.5-flare", name: "2.5 Flare" };
    const added = { id: "gpt-image-2.7", name: "gpt-image-2.7" };
    let models = Promise.resolve([saved, retired]);
    let selected = saved.id;
    mocks.dispatch.mockImplementation(async (command, payload) => {
      if (command === "tool-cards")
        return {
          cards: [{ ...service, configured: true, imageModel: selected }],
          currentProviderId: service.provider.id,
        };
      if (command === "tool-image-models") return models;
      if (command === "set-tool-image-model") {
        selected = payload.model;
        return { model: selected, restartRequired: false };
      }
      return {};
    });
    wrap(<ToolPage app="codex" simple />);
    const picker = await screen.findByRole("combobox", { name: "生图模型" });
    fireEvent.keyDown(picker, { key: "ArrowDown" });
    const initialOption = await screen.findByRole("option", {
      name: retired.name,
    });
    fireEvent.keyDown(initialOption, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("listbox")).toBeNull());

    let finishRefresh!: (value: (typeof saved)[]) => void;
    models = new Promise((resolve) => {
      finishRefresh = resolve;
    });
    fireEvent.keyDown(picker, { key: "ArrowDown" });
    expect(await screen.findByRole("listbox")).toBeVisible();
    expect(screen.queryByRole("option", { name: retired.name })).toBeNull();
    await act(async () => finishRefresh([saved, added]));
    const newOption = await screen.findByRole("option", { name: "2.7" });
    expect(screen.queryByRole("option", { name: retired.name })).toBeNull();
    fireEvent.click(newOption);
    await waitFor(() =>
      expect(mocks.dispatch).toHaveBeenCalledWith("set-tool-image-model", {
        app: "codex",
        groupId: service.groupId,
        providerId: service.provider.id,
        model: added.id,
      }),
    );
    await waitFor(() => expect(picker).toHaveTextContent("2.7"));
  });
  it("identifies a retired saved model on a known image-capable card even without platform metadata", async () => {
    Element.prototype.scrollIntoView ??= vi.fn();
    mocks.dispatch.mockImplementation(async (command) => {
      if (command === "tool-cards") {
        return {
          cards: [
            {
              ...service,
              configured: true,
              imageModel: "gpt-image-2.5-sunburst",
              platform: undefined,
            },
          ],
          currentProviderId: service.provider.id,
        };
      }
      return [];
    });
    wrap(<ToolPage app="codex" simple />);
    expect(
      await screen.findByText("当前分组已不提供所选模型，请重新选择。"),
    ).toBeVisible();
    const picker = screen.getByRole("combobox", { name: "生图模型" });
    expect(picker).toHaveTextContent("2.5 Sunburst");
    fireEvent.keyDown(picker, { key: "ArrowDown" });
    expect(
      await screen.findByRole("option", { name: /跟随网关/ }),
    ).toBeVisible();
    expect(screen.queryByRole("option", { name: "2.5 Sunburst" })).toBeNull();
    expect(mocks.dispatch).not.toHaveBeenCalledWith(
      "set-tool-image-model",
      expect.anything(),
    );
  });
  it("requires a chosen replacement before removing the current group", async () => {
    mocks.dispatch.mockImplementation((command) =>
      Promise.resolve(
        command === "tool-cards"
          ? {
              cards: [official, { ...service, configured: true }],
              currentProviderId: service.provider.id,
            }
          : {},
      ),
    );
    wrap(<ToolPage app="codex" simple />);
    await openGroupActions();
    fireEvent.click(
      await screen.findByRole("menuitem", {
        name: `移除 ${service.provider.name}`,
      }),
    );
    const confirm = screen.getByRole("button", { name: "切换并移除" });
    expect(confirm).toBeDisabled();
    fireEvent.change(screen.getByRole("combobox", { name: "替代分组" }), {
      target: { value: official.provider.id },
    });
    fireEvent.click(confirm);
    await waitFor(() =>
      expect(mocks.dispatch).toHaveBeenCalledWith("remove-tool-card", {
        app: "codex",
        providerId: service.provider.id,
        groupId: 7,
        replacementId: official.provider.id,
      }),
    );
  });
  it("blocks removal if the chosen replacement disappears while the dialog is open", async () => {
    const client = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    const original = { ...service, configured: true };
    const cards = {
      cards: [original, official],
      currentProviderId: original.provider.id,
    };
    mocks.dispatch.mockResolvedValue(cards);
    render(
      <QueryClientProvider client={client}>
        <ToolPage app="codex" simple />
      </QueryClientProvider>,
    );
    await openGroupActions();
    fireEvent.click(
      await screen.findByRole("menuitem", {
        name: `移除 ${service.provider.name}`,
      }),
    );
    const confirm = screen.getByRole("button", { name: "切换并移除" });
    fireEvent.change(screen.getByRole("combobox", { name: "替代分组" }), {
      target: { value: official.provider.id },
    });
    expect(confirm).toBeEnabled();
    act(() => {
      client.setQueryData(["tool-cards", "codex"], {
        ...cards,
        cards: [original],
      });
    });
    await waitFor(() => expect(confirm).toBeDisabled());
    fireEvent.click(confirm);
    expect(mocks.dispatch).not.toHaveBeenCalledWith(
      "remove-tool-card",
      expect.anything(),
    );
  });
  it("removes an unused group without activating another provider", async () => {
    wrap(<ToolPage app="codex" simple />);
    await openGroupActions();
    fireEvent.click(
      await screen.findByRole("menuitem", {
        name: `移除 ${service.provider.name}`,
      }),
    );
    expect(screen.queryByText("替代分组")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "确认移除" }));
    await waitFor(() =>
      expect(mocks.dispatch).toHaveBeenCalledWith("remove-tool-card", {
        app: "codex",
        providerId: service.provider.id,
        groupId: 7,
      }),
    );
  });
  it("loads saved cards offline and refreshes them once the browser reconnects", async () => {
    const wasOnline = onlineManager.isOnline();
    onlineManager.setOnline(false);
    try {
      wrap(<ToolPage app="codex" simple />);
      expect(
        await screen.findByText("OpenAI", { selector: "h3" }),
      ).toHaveAttribute("title", service.provider.name);
      expect(mocks.dispatch).toHaveBeenCalledWith("tool-cards", {
        app: "codex",
      });
      mocks.dispatch.mockClear();
      act(() => onlineManager.setOnline(true));
      await waitFor(() =>
        expect(mocks.dispatch).toHaveBeenCalledWith("tool-cards", {
          app: "codex",
        }),
      );
    } finally {
      onlineManager.setOnline(wasOnline);
    }
  });

  it("replaces raw API loading diagnostics with a concise retry message", async () => {
    mocks.dispatch.mockImplementation((command) =>
      command === "keys"
        ? Promise.reject(
            "连接失败 https://example.invalid/private?token=fixture",
          )
        : Promise.resolve({ cards: [service], currentProviderId: null }),
    );
    wrap(<ToolPage app="codex" />);
    fireEvent.click(
      await screen.findByRole("button", {
        name: "启动 AIHubMix · OpenAI",
      }),
    );
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "加载 API 列表失败，请重试。",
    );
    expect(screen.queryByText(/example.invalid/)).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "重试" })).toBeEnabled();
  });

  it("keeps service warnings useful without exposing raw diagnostics", async () => {
    mocks.dispatch.mockResolvedValue({
      cards: [service],
      currentProviderId: null,
      warning:
        "模型服务暂不可用：https://example.invalid/private?token=fixture",
    });
    wrap(<ToolPage app="codex" simple />);
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "模型服务暂不可用，请重试。",
    );
    expect(screen.queryByText(/example.invalid/)).not.toBeInTheDocument();
  });

  it("offers a single tool selector on the simple home", async () => {
    const onSelectApp = vi.fn();
    wrap(<ToolPage app="codex" simple onSelectApp={onSelectApp} />);
    fireEvent.click(
      await screen.findByRole("button", { name: /选择 AI 工具，当前为 Codex/ }),
    );
    expect(
      screen.getByRole("button", { name: "DeepSeek Harness" }),
    ).toBeEnabled();
    fireEvent.click(screen.getByRole("button", { name: "Claude Code" }));
    expect(onSelectApp).toHaveBeenCalledWith("claude");
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });
  it("offers onboarding when only the official account is present", async () => {
    mocks.dispatch.mockResolvedValue({
      cards: [official],
      groups: [],
      currentProviderId: null,
    });
    wrap(<ToolPage app="codex" simple />);
    expect(await screen.findByText("还没有添加模型分组")).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "添加分组" }),
    ).toBeInTheDocument();
    expect(screen.queryByText("OpenAI Official")).not.toBeInTheDocument();
  });
  it("offers a direct official restore on the Codex home without a group card", async () => {
    wrap(<ToolPage app="codex" simple />);
    fireEvent.click(
      await screen.findByRole("button", { name: "恢复官方登录" }),
    );
    await waitFor(() =>
      expect(mocks.dispatch).toHaveBeenCalledWith("start-tool-card", {
        app: "codex",
        providerId: "codex-official",
      }),
    );
    expect(
      await screen.findByText(/请重启 Codex；如果官方登录已失效/),
    ).toBeInTheDocument();
    expect(
      screen.queryByText("OpenAI Official", { selector: "h3" }),
    ).not.toBeInTheDocument();
  });
  it("shows the official configuration as a status without a redundant restore action", async () => {
    mocks.dispatch.mockImplementation((command) =>
      Promise.resolve(
        command === "tool-cards"
          ? {
              cards: [official, service],
              groups: [],
              currentProviderId: "codex-official",
            }
          : {},
      ),
    );
    wrap(<ToolPage app="codex" simple />);
    expect(await screen.findByText("当前为官方配置")).toHaveAttribute(
      "role",
      "status",
    );
    expect(
      screen.queryByRole("button", { name: /当前为官方配置|恢复官方登录/ }),
    ).toBeNull();
    expect(mocks.dispatch).not.toHaveBeenCalledWith(
      "start-tool-card",
      expect.anything(),
    );
  });
  it("activates a legacy group from home without asking for a key", async () => {
    wrap(<ToolPage app="codex" simple />);
    fireEvent.click(
      await screen.findByRole("button", {
        name: "切换到 AIHubMix · OpenAI",
      }),
    );
    await waitFor(() =>
      expect(mocks.dispatch).toHaveBeenCalledWith("start-tool-card", {
        app: "codex",
        providerId: service.provider.id,
      }),
    );
    expect(screen.queryByLabelText("API Key")).not.toBeInTheDocument();
  });
  it("shows the active service and switches a configured group directly", async () => {
    mocks.dispatch.mockImplementation((command) =>
      Promise.resolve(
        command === "tool-cards"
          ? {
              cards: [official, { ...service, configured: true }],
              groups: [],
              currentProviderId: official.provider.id,
            }
          : {},
      ),
    );
    wrap(<ToolPage app="codex" simple />);
    await screen.findByText("OpenAI", { selector: "h3" });
    expect(screen.queryByText("OpenAI Official")).not.toBeInTheDocument();
    expect(screen.queryByText("使用中")).not.toBeInTheDocument();
    fireEvent.click(
      screen.getByRole("button", { name: "切换到 AIHubMix · OpenAI" }),
    );
    await waitFor(() =>
      expect(mocks.dispatch).toHaveBeenCalledWith("start-tool-card", {
        app: "codex",
        providerId: service.provider.id,
      }),
    );
  });
  it.each([true, false])(
    "allows the active Codex group to be reapplied (simple=%s)",
    async (simple) => {
      mocks.dispatch.mockImplementation((command) =>
        Promise.resolve(
          command === "tool-cards"
            ? {
                cards: [official, { ...service, configured: true }],
                groups: [],
                currentProviderId: service.provider.id,
              }
            : {},
        ),
      );
      wrap(<ToolPage app="codex" simple={simple} />);
      if (simple) await openGroupActions();
      const button = await screen.findByRole(simple ? "menuitem" : "button", {
        name: "重新启用 AIHubMix · OpenAI",
      });
      if (!simple) expect(screen.getByText("使用中")).toBeInTheDocument();
      fireEvent.click(button);
      await waitFor(() =>
        expect(mocks.dispatch).toHaveBeenCalledWith("start-tool-card", {
          app: "codex",
          providerId: service.provider.id,
        }),
      );
      const notice = await screen.findByText(/请重启 Codex，使配置生效/);
      expect(notice).toHaveAttribute("role", "status");
      expect(notice).not.toHaveTextContent("命令行生图备用方式");
      expect(
        screen.getByText("命令行生图备用方式").closest("details"),
      ).not.toHaveAttribute("open");
    },
  );
  it.each(
    [true, false].flatMap((simple) =>
      [
        ["openai", true],
        ["openai_responses", true],
        ["OpenAI", true],
        ["openai_chat", false],
        ["anthropic", false],
        ["deepseek", false],
        [undefined, false],
      ].map(([platform, expected]) => ({ simple, platform, expected })),
    ),
  )(
    "shows reapply only for known direct Responses platforms (simple=$simple, platform=$platform)",
    async ({ simple, platform, expected }) => {
      mocks.dispatch.mockImplementation((command) =>
        Promise.resolve(
          command === "tool-cards"
            ? {
                cards: [
                  {
                    ...service,
                    configured: true,
                    platform,
                    legacyEndpoint: true,
                  },
                ],
                groups: [],
                currentProviderId: service.provider.id,
              }
            : {},
        ),
      );
      wrap(<ToolPage app="codex" simple={Boolean(simple)} />);
      if (simple) await openGroupActions();
      else await screen.findByText("使用中");
      const button = screen.queryByRole(simple ? "menuitem" : "button", {
        name: "重新启用 AIHubMix · OpenAI",
      });
      expect(screen.queryByText(/切换至标准 HTTP/)).toBeNull();
      if (expected) expect(button).toBeEnabled();
      else expect(button).not.toBeInTheDocument();
    },
  );
  it("does not offer Codex reapply to other tools", async () => {
    mocks.dispatch.mockImplementation((command) =>
      Promise.resolve(
        command === "tool-cards"
          ? {
              cards: [{ ...service, configured: true }],
              groups: [],
              currentProviderId: service.provider.id,
            }
          : {},
      ),
    );
    wrap(<ToolPage app="claude" simple />);
    await openGroupActions();
    expect(
      screen.queryByRole("menuitem", { name: /重新启用/ }),
    ).not.toBeInTheDocument();
  });
  it("allows manual key selection in the advanced view before reapplying an unconfigured active group", async () => {
    mocks.dispatch.mockImplementation((command) =>
      Promise.resolve(
        command === "tool-cards"
          ? {
              cards: [service],
              groups: [],
              currentProviderId: service.provider.id,
            }
          : command === "keys"
            ? keys
            : {},
      ),
    );
    wrap(<ToolPage app="codex" />);
    fireEvent.click(
      await screen.findByRole("button", {
        name: "重新启用 AIHubMix · OpenAI",
      }),
    );
    expect(await screen.findByLabelText("API Key")).toBeInTheDocument();
    expect(
      mocks.dispatch.mock.calls.some(
        ([command]) => command === "start-tool-card",
      ),
    ).toBe(false);
  });
  it("does not issue duplicate reapply requests while one is pending", async () => {
    let finish!: (value: object) => void;
    mocks.dispatch.mockImplementation((command) =>
      command === "tool-cards"
        ? Promise.resolve({
            cards: [{ ...service, configured: true }],
            groups: [],
            currentProviderId: service.provider.id,
          })
        : new Promise((resolve) => {
            finish = resolve;
          }),
    );
    wrap(<ToolPage app="codex" simple />);
    const trigger = await openGroupActions();
    const button = await screen.findByRole("menuitem", {
      name: "重新启用 AIHubMix · OpenAI",
    });
    fireEvent.click(button);
    fireEvent.click(button);
    expect(trigger).toBeDisabled();
    expect(
      mocks.dispatch.mock.calls.filter(
        ([command]) => command === "start-tool-card",
      ),
    ).toHaveLength(1);
    await act(async () => finish({}));
  });
  it("labels successful CLI setup as a fallback and does not claim native images were verified", async () => {
    mocks.imagegenGuide.mockResolvedValue({ status: "written" });
    mocks.dispatch.mockImplementation((command) =>
      Promise.resolve(
        command === "tool-cards"
          ? {
              cards: [{ ...service, configured: true }],
              groups: [],
              currentProviderId: service.provider.id,
            }
          : {},
      ),
    );
    wrap(<ToolPage app="codex" simple />);
    await openGroupActions();
    fireEvent.click(
      await screen.findByRole("menuitem", {
        name: "重新启用 AIHubMix · OpenAI",
      }),
    );
    const notice = await screen.findByText(/请重启 Codex，使配置生效/);
    expect(notice).not.toHaveTextContent("命令行生图备用方式");
    expect(
      screen.getByText("命令行生图备用方式").closest("details"),
    ).not.toHaveAttribute("open");
    expect(notice).not.toHaveTextContent("原生生图已配置");
  });
  it("reuses CC cards with official restore, no model picker, and no arbitrary supplier actions", async () => {
    wrap(<ToolPage app="codex" />);
    await screen.findByText("AIHubMix · OpenAI");
    expect(screen.queryByLabelText("模型")).not.toBeInTheDocument();
    expect(screen.queryByLabelText("服务地址")).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "添加供应商" }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: /更多|More/ }),
    ).not.toBeInTheDocument();
    fireEvent.click(
      screen.getByRole("button", { name: "启动 OpenAI Official" }),
    );
    await waitFor(() =>
      expect(mocks.dispatch).toHaveBeenCalledWith("start-tool-card", {
        app: "codex",
        providerId: "codex-official",
      }),
    );
    expect(await screen.findByRole("status")).toHaveTextContent(
      "已切换到 OpenAI Official",
    );
  });
  it("selects only an active Key belonging to the card's exact group, without selecting a model", async () => {
    wrap(<ToolPage app="codex" />);
    fireEvent.click(
      await screen.findByRole("button", { name: "启动 AIHubMix · OpenAI" }),
    );
    expect(
      mocks.dispatch.mock.calls.some(([c]) => c === "start-tool-card"),
    ).toBe(false);
    await screen.findByRole("option", { name: /OpenAI Key/ });
    expect(
      screen.queryByRole("option", { name: /DeepSeek Key|已禁用 Key/ }),
    ).not.toBeInTheDocument();
    fireEvent.change(screen.getByLabelText("API Key"), {
      target: { value: "10" },
    });
    fireEvent.click(screen.getByRole("button", { name: "保存并启动" }));
    await waitFor(() =>
      expect(mocks.dispatch).toHaveBeenCalledWith("start-tool-card", {
        app: "codex",
        providerId: service.provider.id,
        keyId: 10,
      }),
    );
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );
  });
  it("retains the Key editor on failure and prevents duplicate starts while activation is pending", async () => {
    let fail!: (error: unknown) => void;
    mocks.dispatch.mockImplementation((command) =>
      command === "tool-cards"
        ? Promise.resolve({ cards: [service], currentProviderId: null })
        : command === "keys"
          ? Promise.resolve(keys)
          : new Promise((_, reject) => {
              fail = reject;
            }),
    );
    wrap(<ToolPage app="codex" />);
    fireEvent.click(
      await screen.findByRole("button", { name: "启动 AIHubMix · OpenAI" }),
    );
    await screen.findByRole("option", { name: /OpenAI Key/ });
    fireEvent.change(screen.getByLabelText("API Key"), {
      target: { value: "10" },
    });
    const submit = screen.getByRole("button", { name: "保存并启动" });
    fireEvent.click(submit);
    fireEvent.click(submit);
    expect(
      mocks.dispatch.mock.calls.filter(([c]) => c === "start-tool-card"),
    ).toHaveLength(1);
    await act(async () => {
      fail(new Error("Key 无效"));
    });
    expect(await screen.findByRole("alert")).toHaveTextContent("Key 无效");
    expect(screen.getByLabelText("API Key")).toHaveValue("10");
  });
  it("adds a new platform group card and supports later groups without arbitrary provider settings", async () => {
    let created = false;
    let glmAvailable = false;
    const glm = {
      ...service,
      provider: {
        ...service.provider,
        id: "aihubmix-pi-account-1-service-9",
        name: "AIHubMix · GLM",
      },
      groupId: 9,
    };
    mocks.dispatch.mockImplementation((command) => {
      if (command === "create-tool-card") {
        created = true;
        return Promise.resolve({ providerId: glm.provider.id });
      }
      return Promise.resolve(
        command === "tool-cards"
          ? {
              cards: created ? [service, glm] : [service],
              groups: [
                { id: 7, name: "OpenAI", platform: "openai" },
                { id: 8, name: "DeepSeek", platform: "deepseek" },
                ...(glmAvailable
                  ? [{ id: 9, name: "GLM", platform: "glm" }]
                  : []),
              ],
              currentProviderId: null,
            }
          : [],
      );
    });
    wrap(<ToolPage app="pi" />);
    await screen.findByText("AIHubMix · OpenAI");
    fireEvent.click(screen.getByRole("button", { name: "添加分组" }));
    expect(
      screen.getByRole("option", { name: "OpenAI（已添加）" }),
    ).toBeDisabled();
    expect(
      screen.getByRole("option", { name: "DeepSeek" }),
    ).toBeInTheDocument();
    expect(
      screen.queryByRole("option", { name: "GLM" }),
    ).not.toBeInTheDocument();
    glmAvailable = true;
    fireEvent.click(screen.getByRole("button", { name: "刷新分组" }));
    await screen.findByRole("option", { name: "GLM" });
    fireEvent.change(screen.getByLabelText("平台分组"), {
      target: { value: "9" },
    });
    fireEvent.click(screen.getByRole("button", { name: "确认添加分组" }));
    await screen.findByText("AIHubMix · GLM");
    expect(screen.queryByLabelText("API Key")).not.toBeInTheDocument();
    expect(mocks.dispatch).not.toHaveBeenCalledWith(
      "start-tool-card",
      expect.anything(),
    );
    expect(mocks.dispatch).toHaveBeenCalledWith("create-tool-card", {
      app: "pi",
      groupId: 9,
    });
    expect(screen.queryByLabelText("服务地址")).not.toBeInTheDocument();
  });
  it("reports a successful API creation without exposing local storage diagnostics", async () => {
    mocks.dispatch.mockImplementation((command) =>
      Promise.resolve(
        command === "groups"
          ? [{ id: 7, name: "平台服务", platform: "openai" }]
          : {
              warning:
                "无法写入 /Users/example/private/vault-v2.bin：Permission denied",
            },
      ),
    );
    wrap(<ApplyApiDialog onClose={() => {}} />);
    await screen.findByRole("option", { name: "平台服务 · openai" });
    fireEvent.click(screen.getByRole("button", { name: "确认申请" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "API 已申请成功。本机凭据保存失败，请返回 API 列表查看。",
    );
    expect(screen.queryByText(/vault-v2/)).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "确认申请" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "返回查看 Key" })).toBeEnabled();
  });

  it("creates a platform Key only after explicit confirmation and stops duplicate or uncertain retries", async () => {
    let fail!: (error: unknown) => void;
    const pending = new Promise((_, reject) => {
      fail = reject;
    });
    mocks.dispatch.mockImplementation((command) =>
      command === "groups"
        ? Promise.resolve([{ id: 7, name: "平台服务", platform: "openai" }])
        : pending,
    );
    wrap(<ApplyApiDialog onClose={() => {}} />);
    await screen.findByRole("option", { name: "平台服务 · openai" });
    expect(
      mocks.dispatch.mock.calls.some(([command]) => command === "create-key"),
    ).toBe(false);
    const submit = screen.getByRole("button", { name: "确认申请" });
    fireEvent.click(submit);
    fireEvent.click(submit);
    expect(
      mocks.dispatch.mock.calls.filter(([command]) => command === "create-key"),
    ).toHaveLength(1);
    await act(async () => {
      fail(new Error("timeout"));
    });
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "请先刷新 Key 列表确认结果",
    );
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "确认申请" })).toBeDisabled(),
    );
  });
});

describe("DeepSeek Harness multi-provider experience", () => {
  const card = (id: number, live: boolean | null, configured = true) => ({
    ...service,
    provider: {
      ...service.provider,
      id: `aihubmix-dsh-account-1-service-${id}`,
      name: `分组 ${id}`,
    },
    groupId: id,
    selectedKeyId: configured ? 10 : null,
    configured,
    inLive: live,
  });
  it("offers DSH as a selectable tool rather than an unavailable placeholder", async () => {
    const select = vi.fn();
    wrap(<ToolPage app="codex" simple onSelectApp={select} />);
    fireEvent.click(
      await screen.findByRole("button", { name: /选择 AI 工具/ }),
    );
    const choice = screen.getByRole("button", { name: /DeepSeek Harness/ });
    expect(choice).toBeEnabled();
    fireEvent.click(choice);
    expect(select).toHaveBeenCalledWith("dsh");
    expect(screen.queryByText("待接入")).not.toBeInTheDocument();
  });
  it("shows multiple enabled groups without implying a single current provider", async () => {
    mocks.dispatch.mockImplementation((command) =>
      Promise.resolve(
        command === "tool-cards"
          ? {
              cards: [card(7, true), card(8, true), card(9, null)],
              groups: [],
              currentProviderId: "aihubmix-dsh-account-1-service-7",
            }
          : [],
      ),
    );
    wrap(<ToolPage app="dsh" simple />);
    await screen.findByText("分组 7");
    expect(screen.getAllByText("已启用")).toHaveLength(2);
    expect(screen.queryByText("使用中")).not.toBeInTheDocument();
    expect(screen.getByText("状态未知")).toBeInTheDocument();
    expect(screen.getByText(/支持同时启用多个分组/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "启用 分组 9" })).toBeEnabled();
  });
  it("enables a configured group and tells users to select a model in DSH", async () => {
    mocks.dispatch.mockImplementation((command) =>
      Promise.resolve(
        command === "tool-cards"
          ? {
              cards: [card(7, false)],
              groups: [],
              currentProviderId: null,
            }
          : {},
      ),
    );
    wrap(<ToolPage app="dsh" simple />);
    fireEvent.click(await screen.findByRole("button", { name: "启用 分组 7" }));
    await waitFor(() =>
      expect(mocks.dispatch).toHaveBeenCalledWith("start-tool-card", {
        app: "dsh",
        providerId: "aihubmix-dsh-account-1-service-7",
      }),
    );
    expect(await screen.findByRole("status")).toHaveTextContent(
      "请在 DeepSeek Harness 中选择模型",
    );
  });
});
