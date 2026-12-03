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
      source: "community",
      revision: "fixture",
      downloadBytes: 393081888,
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
import { settingsApi } from "@/lib/api/settings";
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

  it("opens the official account entry without claiming a local installation", async () => {
    const open = vi.spyOn(settingsApi, "openExternal").mockResolvedValue();
    vi.mocked(codexPluginMarket.list).mockResolvedValueOnce({
      source: "community",
      revision: "fixture",
      downloadBytes: 0,
      plugins: [
        {
          id: "adobe",
          name: "adobe",
          displayName: "Adobe",
          description: "",
          version: "",
          author: "",
          license: "",
          requiresAuth: true,
          installed: null,
          skills: 0,
          tags: [],
          inApiCatalog: false,
          officialUrl: "https://chatgpt.com/plugins",
        },
      ],
    });
    openMarket();
    fireEvent.click(
      await screen.findByRole("button", { name: "前往 ChatGPT 连接" }),
    );
    expect(open).toHaveBeenCalledWith("https://chatgpt.com/plugins");
    expect(codexPluginMarket.install).not.toHaveBeenCalled();
    open.mockRestore();
  });

  it("prepares the directory without downloading the complete library", async () => {
    openMarket();
    await screen.findByText(/找到 165 个插件/);
    expect(codexPluginMarket.enable).not.toHaveBeenCalled();
    expect(
      screen.queryByRole("button", { name: /下载完整插件库/ }),
    ).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "同步官方插件" }));
    expect(codexPluginMarket.enable).toHaveBeenCalledWith(
      expect.any(Function),
      false,
    );
    await screen.findByText(/插件目录已启用/);
  });

  it("uses the official category and opens hosted installs on ChatGPT", async () => {
    const open = vi.spyOn(settingsApi, "openExternal").mockResolvedValue();
    const spotifyUrl =
      "https://chatgpt.com/plugins/plugin_asdk_app_68de829bf7648191acd70a907364c67c";
    vi.mocked(codexPluginMarket.list).mockResolvedValueOnce({
      source: "community",
      revision: "fixture",
      downloadBytes: 0,
      plugins: [
        {
          id: "spotify",
          name: "spotify",
          displayName: "Spotify",
          description: "",
          author: "",
          version: "",
          license: "",
          tags: [],
          skills: 0,
          requiresAuth: true,
          installed: null,
          inApiCatalog: false,
          officialUrl: spotifyUrl,
          hosted: true,
          categories: ["entertainment"],
        },
      ],
    });
    openMarket();
    await screen.findByText("Spotify");
    const categories = screen.getByLabelText("官方分类");
    fireEvent.change(categories, { target: { value: "travel" } });
    expect(screen.queryByText("Spotify")).not.toBeInTheDocument();
    fireEvent.change(categories, { target: { value: "entertainment" } });
    fireEvent.click(screen.getByRole("button", { name: "在 ChatGPT 安装" }));
    expect(open).toHaveBeenCalledWith(spotifyUrl);
    expect(
      screen.queryByRole("button", { name: "安装" }),
    ).not.toBeInTheDocument();
    expect(codexPluginMarket.install).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "查看完整官方分类" }));
    expect(open).toHaveBeenCalledWith(
      "https://chatgpt.com/plugins?category=entertainment",
    );
    open.mockRestore();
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
      await screen.findByRole("button", { name: "同步官方插件" }),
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
