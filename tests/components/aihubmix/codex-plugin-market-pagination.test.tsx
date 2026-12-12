import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

vi.mock("@/lib/codexPluginMarket", () => ({
  codexMarketError: (_error: unknown, fallback: string) => fallback,
  codexPluginMarket: {
    list: vi.fn().mockResolvedValue({
      revision: "fixture",
      plugins: Array.from({ length: 165 }, (_, index) => ({
        id: `plugin-${index}`,
        name: `plugin-${index}`,
        displayName: `Plugin ${index}`,
        description: "",
        author: "",
        tags: [],
        requiresAuth: false,
        installed: false,
      })),
    }),
    enable: vi.fn(),
    install: vi.fn(),
    uninstall: vi.fn(),
  },
}));

import { codexPluginMarket } from "@/lib/codexPluginMarket";
import {
  getCodexDesktopPreferences,
  setCodexDesktopPreferences,
} from "@/lib/codexDesktop";
import { CodexPluginMarketDialog } from "@/components/aihubmix/CodexPluginMarketDialog";

function openMarket() {
  render(
    <CodexPluginMarketDialog>
      <button>管理插件</button>
    </CodexPluginMarketDialog>,
  );
  const trigger = screen.getByRole("button", { name: "管理插件" });
  fireEvent.click(trigger);
  return trigger;
}

describe("Codex plugin catalog pagination", () => {
  it("keeps the catalog visible on a local error and clears the warning on refresh", async () => {
    vi.mocked(codexPluginMarket.list).mockResolvedValueOnce({
      revision: "fixture",
      localError: "CODEX_MARKET_CLI_DENIED",
      plugins: [
        {
          id: "demo",
          name: "demo",
          displayName: "Demo",
          description: "",
          author: "",
          version: "",
          license: "",
          tags: [],
          skills: 0,
          requiresAuth: false,
          installed: null,
        },
      ],
    });
    openMarket();
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "无法读取本机插件状态",
    );
    expect(screen.getByText("Demo")).toBeVisible();
    fireEvent.click(screen.getByRole("button", { name: "刷新列表" }));
    await screen.findByText(/找到 165 个插件/);
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(codexPluginMarket.install).not.toHaveBeenCalled();
  });
  it("closes from the header or Escape and returns focus to the opener", async () => {
    const trigger = openMarket();
    const search = screen.getByRole("textbox", { name: "搜索插件" });
    expect(search).toHaveFocus();
    const close = screen.getByRole("button", { name: "关闭插件管理" });
    expect(search.closest(".overflow-y-auto")).not.toContainElement(close);
    fireEvent.click(close);
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    await waitFor(() => expect(trigger).toHaveFocus());

    fireEvent.click(trigger);
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    await waitFor(() => expect(trigger).toHaveFocus());
  });

  it("prepares the directory without downloading the complete library", async () => {
    openMarket();
    await screen.findByText(/找到 165 个插件/);
    expect(codexPluginMarket.enable).not.toHaveBeenCalled();
    expect(
      screen.queryByRole("button", { name: /下载完整插件库/ }),
    ).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "启用插件目录" }));
    expect(codexPluginMarket.enable).toHaveBeenCalledWith();
    expect(codexPluginMarket.install).not.toHaveBeenCalled();
    await screen.findByText(/插件目录已启用/);
  });

  it("filters the unified catalog and installs the selected package", async () => {
    vi.mocked(codexPluginMarket.install).mockResolvedValueOnce({
      pluginId: "dotnet",
      restartRequired: true,
    });
    vi.mocked(codexPluginMarket.list).mockResolvedValueOnce({
      revision: "fixture",
      plugins: [
        {
          id: "dotnet",
          name: "dotnet",
          displayName: ".NET Development",
          description: "",
          author: "",
          version: "",
          license: "",
          tags: [],
          skills: 0,
          requiresAuth: false,
          installed: false,
          categories: ["Developer Tools"],
        },
      ],
    });
    openMarket();
    await screen.findByText(".NET Development");
    const categories = screen.getByLabelText("插件分类");
    fireEvent.change(categories, { target: { value: "travel" } });
    expect(screen.queryByText(".NET Development")).not.toBeInTheDocument();
    fireEvent.change(categories, { target: { value: "developer-tools" } });
    expect(
      screen.queryByRole("button", { name: /在 ChatGPT 安装/ }),
    ).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "安装" }));
    expect(codexPluginMarket.install).toHaveBeenCalledWith(
      "dotnet",
      "fixture",
      expect.any(Function),
    );
    await screen.findByRole("button", { name: "卸载" });
  });
  it("lets users browse past the first 80 and searches the entire catalog", async () => {
    openMarket();
    expect(
      await screen.findByText("找到 165 个插件，已显示 80 个"),
    ).toBeInTheDocument();
    expect(screen.queryByText("Plugin 160")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "加载更多插件" }));
    expect(screen.getByText("Plugin 159")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "加载更多插件" }));
    expect(screen.getByText("Plugin 164")).toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "加载更多插件" }),
    ).not.toBeInTheDocument();
    fireEvent.change(screen.getByLabelText("搜索插件"), {
      target: { value: "plugin-164" },
    });
    expect(screen.getByText("Plugin 164")).toBeInTheDocument();
    expect(screen.getByText("找到 1 个插件")).toBeInTheDocument();
  });

  it("keeps an in-flight market change open until the preference is saved", async () => {
    setCodexDesktopPreferences({ plugins: false });
    let complete!: () => void;
    vi.mocked(codexPluginMarket.enable).mockReturnValueOnce(
      new Promise((resolve) => {
        complete = () => resolve({ restartRequired: true });
      }),
    );
    const trigger = openMarket();
    fireEvent.click(
      await screen.findByRole("button", { name: "启用插件目录" }),
    );
    const close = screen.getByRole("button", { name: "关闭插件管理" });
    expect(close).toBeDisabled();
    fireEvent.click(close);
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
    expect(screen.getByRole("dialog")).toBeVisible();
    expect(getCodexDesktopPreferences().plugins).toBe(false);

    await act(async () => complete());
    expect(getCodexDesktopPreferences().plugins).toBe(true);
    expect(close).toBeEnabled();
    fireEvent.click(close);
    await waitFor(() => expect(trigger).toHaveFocus());
  });
});
