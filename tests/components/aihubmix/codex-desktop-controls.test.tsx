import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));
const backend = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: backend.invoke,
  Channel: class { id = 42; onmessage: (value: unknown) => void = () => {}; },
}));

import { open } from "@tauri-apps/plugin-dialog";
import { CodexDesktopControls } from "@/components/aihubmix/CodexDesktopControls";
import { CodexDesktopSettings } from "@/components/settings/CodexDesktopSettings";
import { getCodexDesktopPreferences, setCodexDesktopPreferences } from "@/lib/codexDesktop";

beforeEach(() => {
  localStorage.clear();
  backend.invoke.mockReset();
  backend.invoke.mockImplementation((command: string) => {
    if (command === "codex_desktop_status") return Promise.resolve({ installed: true, running: false, platform: "macos" });
    throw new Error("Unexpected command");
  });
});

describe("Codex Desktop controls", () => {
  it("validates an app chosen on Home, syncs its catalog, then waits for an explicit launch", async () => {
    const ua = vi
      .spyOn(navigator, "userAgent", "get")
      .mockReturnValue("Windows NT 10.0");
    const path = "D:/Apps/Codex.exe";
    const dialog = vi.mocked(open);
    backend.invoke.mockImplementation(
      async (cmd: string, args: { executablePath?: string }) => {
        if (cmd === "codex_desktop_status")
          return {
            installed: args.executablePath === path,
            platform: "windows",
          };
        if (cmd === "select_codex_desktop_installation")
          return { contextWindow: 100000, model: "test" };
        throw new Error("unexpected launch");
      },
    );
    dialog
      .mockResolvedValueOnce(null)
      .mockResolvedValueOnce("D:/unrelated.exe")
      .mockResolvedValueOnce(path);
    try {
      render(<CodexDesktopControls />);
      const choose = await screen.findByRole("button", { name: "选择程序" });
      fireEvent.click(choose);
      await waitFor(() => expect(choose).toBeEnabled());
      expect(getCodexDesktopPreferences().executablePath).toBe("");
      fireEvent.click(choose);
      expect(await screen.findByRole("alert")).toHaveTextContent("无法识别");
      expect(getCodexDesktopPreferences().executablePath).toBe("");
      fireEvent.click(choose);
      expect(
        await screen.findByRole("button", { name: "启动 Codex" }),
      ).toBeEnabled();
      expect(backend.invoke).toHaveBeenCalledWith(
        "select_codex_desktop_installation",
        { executablePath: path },
      );
      expect(backend.invoke).not.toHaveBeenCalledWith(
        "launch_codex_desktop",
        expect.anything(),
      );
      expect(getCodexDesktopPreferences().executablePath).toBe(path);
    } finally {
      ua.mockRestore();
      dialog.mockReset();
    }
  });

  it("starts without plugin enhancements and keeps the user's preference", async () => {
    setCodexDesktopPreferences({ plugins: true, language: "system" });
    backend.invoke.mockResolvedValueOnce({ installed: true, running: false, platform: "windows" })
      .mockResolvedValueOnce({ status: "started", plugins: "skipped", locale: "not_requested" });
    render(<CodexDesktopControls />);
    fireEvent.click(await screen.findByRole("button", { name: "启动 Codex" }));
    expect(await screen.findByRole("status")).toHaveTextContent("本次已跳过插件增强");
    expect(getCodexDesktopPreferences().plugins).toBe(true);
  });

  it("disables locally even if Codex cannot load markets and retries cleanup separately", async () => {
    setCodexDesktopPreferences({ plugins: true });
    backend.invoke.mockImplementation((cmd: string) => cmd === "disable_codex_plugin_market"
      ? Promise.reject("private detail") : Promise.resolve({}));
    render(<CodexDesktopSettings />);
    fireEvent.click(screen.getByRole("switch", { name: "插件市场" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("市场注册尚未移除");
    expect(getCodexDesktopPreferences().plugins).toBe(false);
    backend.invoke.mockResolvedValue({});
    fireEvent.click(screen.getByRole("button", { name: "重试移除市场注册" }));
    await screen.findByText("插件市场已关闭。");
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("keeps a download in the background and cancels it from the reopened dialog", async () => {
    let cancel!: (reason: string) => void;
    backend.invoke.mockImplementation((cmd, args) => {
      if (cmd === "list_codex_market_plugins") return Promise.resolve({
        revision: "x", plugins: [{ id: "one", name: "one", tags: [], installed: false }],
      });
      if (cmd === "install_codex_market_plugin") {
        args.progress.onmessage({ phase: "downloading", downloaded: 5, total: 10 });
        return new Promise((_, reject) => { cancel = reject; });
      }
      if (cmd === "cancel_codex_market_download") cancel("CODEX_MARKET_CANCELLED");
      return Promise.resolve({});
    });
    render(<CodexDesktopSettings />);
    const trigger = screen.getByRole("button", { name: "管理插件" });
    fireEvent.click(trigger);
    fireEvent.click(await screen.findByRole("button", { name: "安装" }));
    fireEvent.click(screen.getByRole("button", { name: "关闭插件管理" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    fireEvent.click(trigger);
    const progress = await screen.findByRole("progressbar");
    expect(progress).toHaveAttribute("value", "5");
    expect(progress).toHaveAttribute("max", "10");
    fireEvent.click(screen.getByRole("button", { name: "取消下载" }));
    expect(backend.invoke).toHaveBeenCalledWith("cancel_codex_market_download", { channelId: 42 });
    expect(await screen.findByRole("button", { name: "安装" })).toBeEnabled();
    expect(getCodexDesktopPreferences().plugins).toBe(false);
  });
  it.each(["取消", "确认重启"])("requires explicit consent for restart: %s", async (choice) => {
    const path = "D:/Apps/Codex/ChatGPT.exe";
    setCodexDesktopPreferences({ executablePath: path });
    backend.invoke.mockResolvedValueOnce({ installed: true, running: true, platform: "windows" })
      .mockResolvedValueOnce({ status: "confirm_restart" })
      .mockResolvedValueOnce({ status: "started", locale: "applied" });
    render(<CodexDesktopControls />);
    fireEvent.click(await screen.findByRole("button", { name: "启动 Codex" }));
    const button = await screen.findByRole("button", { name: choice });
    expect(backend.invoke).toHaveBeenCalledTimes(2);
    fireEvent.click(button);
    if (choice === "取消") {
      expect(backend.invoke).toHaveBeenCalledTimes(2);
    } else {
      expect(backend.invoke).toHaveBeenLastCalledWith("launch_codex_desktop", {
        executablePath: path, restart: true, language: "zh-CN", plugins: false,
      });
      expect(await screen.findByRole("status")).toHaveTextContent("已确认 Codex");
    }
  });

  it("reports a missing window without claiming launch success", async () => {
    const message = "Codex 进程已启动，但未检测到窗口，请检查桌面和托盘。";
    backend.invoke.mockResolvedValueOnce({ installed: true, platform: "windows" })
      .mockRejectedValueOnce(message);
    render(<CodexDesktopControls />);
    fireEvent.click(await screen.findByRole("button", { name: "启动 Codex" }));
    expect(await screen.findByRole("status")).toHaveTextContent(message);
    expect(screen.getByRole("button", { name: "启动 Codex" })).toBeEnabled();
  });

  it("clears the loading state without showing a success message", async () => {
    setCodexDesktopPreferences({ language: "system", plugins: true, executablePath: "" });
    backend.invoke.mockImplementation((command: string) => command === "codex_desktop_status"
      ? Promise.resolve({ installed: true, running: false, platform: "windows" })
      : Promise.resolve({ status: "started", locale: "not_requested", plugins: "configured" }));
    render(<CodexDesktopControls />);
    fireEvent.click(await screen.findByRole("button", { name: "启动 Codex" }));
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "启动 Codex" })).toBeEnabled(),
    );
    expect(screen.queryByRole("status")).not.toBeInTheDocument();
  });

  it("waits for Windows to report whether the refreshed UI is Chinese", async () => {
    setCodexDesktopPreferences({ language: "zh-CN", plugins: false });
    let finish: (value: unknown) => void = () => {};
    const launch = new Promise((resolve) => { finish = resolve; });
    backend.invoke.mockImplementation((command: string) => command === "codex_desktop_status"
      ? Promise.resolve({ installed: true, running: false, platform: "windows" })
      : launch);
    render(<CodexDesktopControls />);
    fireEvent.click(await screen.findByRole("button", { name: "启动 Codex" }));
    expect(screen.getByRole("button", { name: "正在启动" })).toBeDisabled();

    await act(async () => {
      finish({ status: "started", locale: "applied", plugins: "not_requested" });
    });
    expect(screen.getByRole("status")).toHaveTextContent("已确认 Codex 界面显示简体中文");
    expect(screen.getByRole("button", { name: "启动 Codex" })).toBeEnabled();
  });

  it("surfaces a Windows localization failure after Codex starts", async () => {
    const message = "Codex 已启动，未能连接汉化接口。请完全退出后重试。";
    backend.invoke.mockImplementation((command: string) => command === "codex_desktop_status"
      ? Promise.resolve({ installed: true, running: false, platform: "windows" })
      : Promise.resolve({ status: "partial", locale: "not_confirmed", plugins: "not_requested", message }));
    render(<CodexDesktopControls />);
    fireEvent.click(await screen.findByRole("button", { name: "启动 Codex" }));
    expect(await screen.findByRole("status")).toHaveTextContent(message);
  });

  it("switches Windows launch and plugin operations to the copied installation", async () => {
    const ua = vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Windows NT 10.0");
    try {
      const original = "C:/Program Files/WindowsApps/Codex/app/ChatGPT.exe";
      const destination = "D:/我的程序";
      const copied = `${destination}/Codex/ChatGPT.exe`;
      setCodexDesktopPreferences({ executablePath: original, language: "system" });
      backend.invoke.mockImplementation((command: string, args?: { executablePath?: string }) => {
        if (command === "codex_desktop_status") {
          return Promise.resolve({ installed: true, running: false, platform: "windows", executablePath: args?.executablePath });
        }
        if (command === "pick_directory") return Promise.resolve(destination);
        if (command === "copy_codex_desktop_installation") return Promise.resolve(copied);
        if (command === "select_codex_desktop_installation") return Promise.resolve();
        if (command === "enable_codex_plugin_market") return Promise.resolve({ restartRequired: true });
        if (command === "launch_codex_desktop") return Promise.resolve({ status: "started", locale: "not_requested", plugins: "configured" });
        throw new Error("Unexpected command");
      });
      render(<><CodexDesktopSettings /><CodexDesktopControls /></>);
      fireEvent.click(screen.getByRole("button", { name: "复制到可写目录" }));
      expect(await screen.findByText(/下次从 AIHub 启动时会使用此副本/)).toHaveTextContent(copied);
      expect(backend.invoke).toHaveBeenCalledWith("copy_codex_desktop_installation", {
        executablePath: original,
        destination,
      });
      expect(getCodexDesktopPreferences().executablePath).toBe(copied);
      expect(backend.invoke).toHaveBeenCalledWith("select_codex_desktop_installation", { executablePath: copied });
      fireEvent.click(screen.getByRole("switch", { name: "插件市场" }));
      await screen.findByText(/插件市场已开启/);
      expect(backend.invoke).toHaveBeenCalledWith("enable_codex_plugin_market", {
        executablePath: copied,
      });
      fireEvent.click(await screen.findByRole("button", { name: "启动 Codex" }));
      await waitFor(() => expect(backend.invoke).toHaveBeenCalledWith("launch_codex_desktop", {
        language: "system",
        plugins: true,
        executablePath: copied,
      }));
    } finally {
      ua.mockRestore();
    }
  });

  it.each(["cancelled", "failed"])("preserves the selected program if copying was %s", async (outcome) => {
    const ua = vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Windows NT 10.0");
    try {
      const original = "C:/Apps/Codex.exe";
      const failure = "所选文件夹下已有 Codex 目录，请选择其他位置。";
      setCodexDesktopPreferences({ executablePath: original });
      backend.invoke.mockImplementation((command: string) => {
        if (command === "codex_desktop_status") return Promise.resolve({ installed: true, running: false, platform: "windows", executablePath: original });
        if (command === "pick_directory") return Promise.resolve(outcome === "cancelled" ? null : "D:/Apps");
        if (command === "copy_codex_desktop_installation") return Promise.reject(failure);
        throw new Error("Unexpected command");
      });
      render(<CodexDesktopSettings />);
      fireEvent.click(screen.getByRole("button", { name: "复制到可写目录" }));
      await waitFor(() => expect(screen.getByRole("button", { name: "复制到可写目录" })).toBeEnabled());
      expect(getCodexDesktopPreferences().executablePath).toBe(original);
      if (outcome === "failed") {
        expect(screen.getByRole("alert")).toHaveTextContent(failure);
      } else {
        expect(backend.invoke).not.toHaveBeenCalledWith("copy_codex_desktop_installation", expect.anything());
      }
    } finally {
      ua.mockRestore();
    }
  });

  it("offers manual selection of a Linux desktop executable in settings", async () => {
    const ua = vi.spyOn(navigator, "userAgent", "get").mockReturnValue("X11; Linux x86_64");
    try {
      backend.invoke.mockResolvedValue({ installed: false, running: false, platform: "linux" });
      render(<CodexDesktopSettings />);
      expect(await screen.findByText("未找到，请手动选择")).toBeInTheDocument();
      expect(screen.getByRole("button", { name: "选择 Codex 程序" })).toBeEnabled();
    } finally {
      ua.mockRestore();
    }
  });

  it("restores Store activation without requiring a model catalog from WindowsApps", async () => {
    const ua = vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Windows NT 10.0");
    setCodexDesktopPreferences({ executablePath: "D:/Codex/app/ChatGPT.exe" });
    backend.invoke.mockImplementation((command: string) => {
      if (command === "codex_desktop_status") return Promise.resolve({ installed: true, running: false, platform: "windows" });
      if (command === "select_codex_desktop_installation") return Promise.resolve({ storeActivation: true });
      throw new Error("Unexpected command");
    });
    try {
      render(<CodexDesktopSettings />);
      fireEvent.click(await screen.findByRole("button", { name: "恢复自动查找" }));
      expect(await screen.findByText(/已选择 Microsoft Store 版 Codex/)).toBeInTheDocument();
      expect(getCodexDesktopPreferences().executablePath).toBe("");
      expect(screen.queryByText(/模型目录已更新/)).toBeNull();
    } finally {
      ua.mockRestore();
    }
  });

  it("keeps the previous program when its model catalog cannot be refreshed", async () => {
    const ua = vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Windows NT 10.0");
    const original = "D:/Codex/app/ChatGPT.exe";
    setCodexDesktopPreferences({ executablePath: original });
    backend.invoke.mockImplementation((command: string) => {
      if (command === "codex_desktop_status") return Promise.resolve({ installed: true, running: false, platform: "windows", executablePath: original });
      if (command === "select_codex_desktop_installation") return Promise.reject("无法更新 Codex 模型目录");
      throw new Error("Unexpected command");
    });
    try {
      render(<CodexDesktopSettings />);
      fireEvent.click(await screen.findByRole("button", { name: "恢复自动查找" }));
      expect(await screen.findByRole("alert")).toHaveTextContent("无法更新 Codex 模型目录");
      expect(getCodexDesktopPreferences().executablePath).toBe(original);
    } finally {
      ua.mockRestore();
    }
  });

  it("reports the window actually written after selecting an installation", async () => {
    const ua = vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Windows NT 10.0");
    setCodexDesktopPreferences({ executablePath: "D:/Codex/app/ChatGPT.exe" });
    backend.invoke.mockImplementation((command: string) => {
      if (command === "codex_desktop_status") return Promise.resolve({ installed: true, running: false, platform: "windows" });
      if (command === "select_codex_desktop_installation") return Promise.resolve({ model: "gpt-6.2-sol", contextWindow: 500000 });
      throw new Error("Unexpected command");
    });
    try {
      render(<CodexDesktopSettings />);
      fireEvent.click(await screen.findByRole("button", { name: "恢复自动查找" }));
      expect(await screen.findByText(/当前 gpt-6.2-sol 的窗口为 500K/)).toBeInTheDocument();
    } finally {
      ua.mockRestore();
    }
  });

  it("shows the Linux graphical session requirement on launch", async () => {
    const message = "请在 Linux 图形桌面中启动 Codex。";
    backend.invoke.mockImplementation((command: string) => command === "codex_desktop_status"
      ? Promise.resolve({ installed: true, running: false, platform: "linux" })
      : Promise.reject(message));
    render(<CodexDesktopControls />);
    fireEvent.click(await screen.findByRole("button", { name: "启动 Codex" }));
    expect(await screen.findByRole("status")).toHaveTextContent(message);
  });

  it("allows retrying after plugin synchronization finishes", async () => {
    const message = "插件目录正在更新，请稍后再启动 Codex。";
    backend.invoke.mockImplementation((command: string) => command === "codex_desktop_status"
      ? Promise.resolve({ installed: true, running: false, platform: "windows" })
      : Promise.reject(message));
    render(<CodexDesktopControls />);
    fireEvent.click(await screen.findByRole("button", { name: "启动 Codex" }));
    expect(await screen.findByText(message)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "启动 Codex" })).toBeEnabled();
  });

  it("shows actual download progress and the verification phase", async () => {
    let report: (value: unknown) => void = () => {};
    let finish: (value: unknown) => void = () => {};
    backend.invoke.mockImplementation((command: string, args?: { progress?: { onmessage: (value: unknown) => void } }) => {
      if (command === "list_codex_market_plugins") {
        return Promise.resolve({ revision: "test", plugins: [{
          id: "test", name: "test", displayName: "Test Plugin", description: "", tags: [], installed: false,
        }] });
      }
      if (command === "install_codex_market_plugin") {
        report = (value) => args?.progress?.onmessage(value);
        return new Promise((resolve) => { finish = resolve; });
      }
      if (command === "codex_desktop_status") return Promise.resolve({ installed: true, running: false, platform: "macos" });
      throw new Error("Unexpected command");
    });
    render(<CodexDesktopSettings />);
    fireEvent.click(screen.getByRole("button", { name: "管理插件" }));
    fireEvent.click(await screen.findByRole("button", { name: "安装" }));
    act(() => report({ phase: "downloading", downloaded: 25 * 1024, total: 100 * 1024 }));
    expect(screen.getByText(/25\.0 KiB \/ 100\.0 KiB（25%）/)).toBeInTheDocument();
    expect(screen.getByRole("progressbar", { name: "插件下载进度" })).toHaveValue(25 * 1024);
    act(() => report({ phase: "verifying", downloaded: 100, total: 100 }));
    expect(screen.getByText(/正在校验插件文件/)).toBeInTheDocument();
    expect(screen.queryByRole("progressbar")).not.toBeInTheDocument();
    await act(async () => finish({ revision: "test", restartRequired: true }));
    expect(screen.queryByText(/正在校验插件文件/)).not.toBeInTheDocument();
  });

  it("allows retry after a failed directory request", async () => {
    backend.invoke.mockImplementation((command: string) => command === "enable_codex_plugin_market"
      ? Promise.reject("无法连接插件下载站")
      : Promise.resolve({ installed: true, running: false, platform: "macos" }));
    render(<CodexDesktopSettings />);
    fireEvent.click(screen.getByRole("switch", { name: "插件市场" }));
    expect(await screen.findByText("无法连接插件下载站")).toBeInTheDocument();
    expect(screen.queryByText(/正在启用插件目录/)).not.toBeInTheDocument();
    expect(screen.getByRole("switch", { name: "插件市场" })).toHaveAttribute("data-state", "unchecked");
    backend.invoke.mockResolvedValue({ revision: "retry", restartRequired: true });
    fireEvent.click(screen.getByRole("switch", { name: "插件市场" }));
    await waitFor(() =>
      expect(screen.getByRole("switch", { name: "插件市场" })).toHaveAttribute("data-state", "checked"),
    );
    expect(screen.queryByText("无法连接插件下载站")).not.toBeInTheDocument();
    expect(screen.queryByText(/正在启用插件目录/)).not.toBeInTheDocument();
  });
  it("launches with the requested preferences and shows when Public placement is unconfirmed", async () => {
    setCodexDesktopPreferences({ language: "zh-CN", plugins: true, executablePath: "" });
    backend.invoke.mockImplementation((command: string) => {
      if (command === "codex_desktop_status") return Promise.resolve({ installed: true, running: false, platform: "macos" });
      if (command === "launch_codex_desktop") return Promise.resolve({ status: "partial", locale: "applied", plugins: "not_confirmed" });
      throw new Error("Unexpected command");
    });
    render(<CodexDesktopControls />);
    fireEvent.click(await screen.findByRole("button", { name: "启动 Codex" }));
    await waitFor(() => expect(backend.invoke).toHaveBeenCalledWith("launch_codex_desktop", { language: "zh-CN", plugins: true, executablePath: "" }));
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "启动 Codex" })).toBeEnabled(),
    );
    expect(screen.getByRole("status")).toHaveTextContent("已确认 Codex 界面显示简体中文");
    expect(screen.getByRole("status")).toHaveTextContent("「公开」中的本机插件展示尚未确认。");
  });

  it.each([
    ["macos", "未能自动退出 Codex，请保存工作并手动退出后重试。"],
    ["windows", "未能自动退出 Codex，请保存工作并手动退出后重试。"],
    ["linux", "请保存工作并完全退出 Codex（包括托盘），再重新启动。"],
  ])("explains an unsuccessful quit on %s", async (platform, message) => {
    backend.invoke.mockImplementation((command: string) => command === "codex_desktop_status"
      ? Promise.resolve({ installed: true, running: true, platform })
      : Promise.resolve({ status: "already_running", locale: "not_requested", plugins: "not_confirmed" }));
    // Resolve the mocked platform before the click can fall back to the host's user agent.
    await act(async () => { render(<CodexDesktopControls />); });
    fireEvent.click(await screen.findByRole("button", { name: "启动 Codex" }));
    expect(await screen.findByText(message)).toBeInTheDocument();
    expect(screen.queryByText(/已生效/)).not.toBeInTheDocument();
  });

  it("shows only known safe launch errors", async () => {
    backend.invoke.mockImplementation((command: string) => command === "codex_desktop_status"
      ? Promise.resolve({ installed: true, running: false, platform: "windows" })
      : Promise.reject("检查 Codex Desktop 超时"));
    render(<CodexDesktopControls />);
    fireEvent.click(await screen.findByRole("button", { name: "启动 Codex" }));
    expect(await screen.findByText("检查 Codex Desktop 超时")).toBeInTheDocument();
  });

  it("does not show unexpected launch errors containing sensitive information", async () => {
    backend.invoke.mockImplementation((command: string) => command === "codex_desktop_status"
      ? Promise.resolve({ installed: true, running: false, platform: "windows" })
      : Promise.reject("secret-api-key"));
    render(<CodexDesktopControls />);
    fireEvent.click(await screen.findByRole("button", { name: "启动 Codex" }));
    expect(await screen.findByText(/启动失败，请检查/)).toBeInTheDocument();
    expect(screen.queryByText(/secret-api-key/)).not.toBeInTheDocument();
  });

  it("only stores the plugin preference after the market is registered", async () => {
    backend.invoke.mockImplementation((command: string) => {
      if (command === "enable_codex_plugin_market") return Promise.resolve({ revision: "fixed-revision", restartRequired: true });
      throw new Error("Unexpected command");
    });
    render(<CodexDesktopSettings />);
    const plugins = screen.getByRole("switch", { name: "插件市场" });
    expect(plugins).not.toBeChecked();
    fireEvent.click(plugins);
    await waitFor(() => expect(plugins).toBeChecked());
    expect(backend.invoke).toHaveBeenCalledWith("enable_codex_plugin_market", { executablePath: "" });
    expect(localStorage.getItem("aihubmix:codex-desktop-preferences")).toContain('"plugins":true');
    expect(screen.getByRole("status")).toHaveTextContent("插件市场已开启");
    expect(screen.queryByText(/插件支持已生效/)).not.toBeInTheDocument();
  });

  it("leaves the plugin setting off when registration fails", async () => {
    backend.invoke.mockRejectedValue(new Error("private transport details"));
    render(<CodexDesktopSettings />);
    const plugins = screen.getByRole("switch", { name: "插件市场" });
    fireEvent.click(plugins);
    expect(await screen.findByRole("alert")).toHaveTextContent("操作未能确认");
    expect(plugins).not.toBeChecked();
    expect(screen.queryByText(/private transport details/)).not.toBeInTheDocument();
  });

  it("shows a safe, helpful message for rate limits", async () => {
    backend.invoke.mockRejectedValue("CODEX_MARKET_RATE_LIMITED");
    render(<CodexDesktopSettings />);
    fireEvent.click(screen.getByRole("switch", { name: "插件市场" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("插件目录访问暂时达到次数限制，请稍后再试。");
    expect(screen.queryByText(/CODEX_MARKET_RATE_LIMITED/)).not.toBeInTheDocument();
  });

  it("turns off the market without uninstalling plugins", async () => {
    setCodexDesktopPreferences({ plugins: true });
    backend.invoke.mockImplementation((command: string) => {
      if (command === "disable_codex_plugin_market") return Promise.resolve({ restartRequired: true });
      throw new Error("Unexpected command");
    });
    render(<CodexDesktopSettings />);
    const plugins = screen.getByRole("switch", { name: "插件市场" });
    fireEvent.click(plugins);
    await waitFor(() => expect(plugins).not.toBeChecked());
    expect(screen.getByRole("status")).toHaveTextContent("插件市场已关闭");
    expect(backend.invoke).toHaveBeenCalledWith("disable_codex_plugin_market", { executablePath: "" });
    expect(backend.invoke).not.toHaveBeenCalledWith("uninstall_codex_market_plugin", expect.anything());
    expect(localStorage.getItem("aihubmix:codex-desktop-preferences")).toContain('"plugins":false');
  });

  it("keeps the bundled Computer Use install in Codex when enabling plugins", async () => {
    const os = vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Windows NT 10.0");
    try {
      const executablePath = "D:/Apps/Codex/ChatGPT.exe";
      setCodexDesktopPreferences({ executablePath });
      backend.invoke.mockImplementation((command: string) => {
        if (command === "codex_desktop_status")
          return Promise.resolve({ installed: true, running: false, platform: "windows", executablePath });
        if (command === "list_codex_market_plugins")
          return Promise.resolve({
            source: "test",
            revision: "fixed",
            plugins: [
              {
                id: "hello", name: "hello", displayName: "Hello Plugin",
                description: "", tags: [], installed: false, requiresAuth: false,
              },
              {
                id: "computer-use", name: "computer-use", displayName: "Computer Use",
                description: "", tags: [], installed: false, requiresAuth: true,
              },
            ],
          });
        if (command === "enable_codex_plugin_market")
          return Promise.resolve({ restartRequired: true });
        throw new Error("Unexpected command");
      });
      render(<CodexDesktopSettings />);
      fireEvent.click(screen.getByRole("button", { name: "管理插件" }));
      await screen.findByText("Hello Plugin");
      expect(screen.queryByText("Computer Use")).not.toBeInTheDocument();
      fireEvent.click(screen.getByRole("button", { name: "启用插件目录" }));
      await screen.findByText(/插件目录已启用/);
      expect(screen.queryByText("Computer Use")).not.toBeInTheDocument();
      expect(screen.queryByRole("button", { name: "在 Codex 中打开" })).not.toBeInTheDocument();

      const search = screen.getByRole("textbox", { name: "搜索插件" });
      fireEvent.change(search, { target: { value: "compute use" } });
      expect(screen.getByText("没有找到匹配的插件。")).toBeVisible();
      expect(screen.queryByText("Hello Plugin")).not.toBeInTheDocument();
      expect(backend.invoke).toHaveBeenCalledWith(
        "enable_codex_plugin_market",
        { executablePath },
      );
      expect(backend.invoke).not.toHaveBeenCalledWith("open_codex_computer_use", expect.anything());
      expect(backend.invoke).not.toHaveBeenCalledWith("install_codex_market_plugin", expect.anything());
    } finally {
      os.mockRestore();
    }
  });

  it("does not offer a desktop Computer Use install on Linux", async () => {
    const os = vi.spyOn(navigator, "userAgent", "get").mockReturnValue("X11; Linux x86_64");
    const platform = vi.spyOn(navigator, "platform", "get").mockReturnValue("Linux x86_64");
    try {
      setCodexDesktopPreferences({ plugins: true });
      backend.invoke.mockImplementation((command: string) => {
        if (command === "codex_desktop_status")
          return Promise.resolve({ installed: true, running: false, platform: "linux" });
        return Promise.resolve({
          source: "test",
          revision: "fixed",
          plugins: [{
            id: "computer-use", name: "computer-use", displayName: "Computer Use",
            description: "", requiresAuth: false, tags: [], installed: false,
            officialUrl: "https://learn.chatgpt.com/docs/computer-use",
          }],
        });
      });
      render(<CodexDesktopSettings />);
      fireEvent.click(screen.getByRole("button", { name: "管理插件" }));
      await screen.findByText("没有找到匹配的插件。");
      expect(screen.queryByText("Computer Use")).not.toBeInTheDocument();
      expect(screen.queryByRole("button", { name: "安装" })).not.toBeInTheDocument();
    } finally {
      platform.mockRestore();
      os.mockRestore();
    }
  });

  it("searches and installs a community plugin without claiming account authorization", async () => {
    backend.invoke.mockImplementation((command: string) => {
      if (command === "list_codex_market_plugins") return Promise.resolve({
        source: "社区公开插件缓存", revision: "fixed-revision", plugins: [
          { id: "one", name: "notes", displayName: "Notes", description: "笔记", author: "Example", tags: [], skills: 1, requiresAuth: false, installed: false },
          { id: "two", name: "drive", displayName: "Drive", description: "云盘", author: "Example", tags: [], skills: 2, requiresAuth: true, installed: false },
        ],
      });
      if (command === "install_codex_market_plugin") return Promise.resolve({ pluginId: "two", restartRequired: true });
      throw new Error("Unexpected command");
    });
    render(<CodexDesktopSettings />);
    fireEvent.click(screen.getByRole("button", { name: "管理插件" }));
    expect(await screen.findByText("Drive")).toBeInTheDocument();
    expect(screen.getByText(/可能读取本机文件或运行代码/)).toBeInTheDocument();
    fireEvent.change(screen.getByRole("textbox", { name: "搜索插件" }), { target: { value: "Drive" } });
    expect(screen.queryByText("Notes")).not.toBeInTheDocument();
    expect(screen.getByText("Example · 可能需要授权")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "安装" }));
    await waitFor(() => expect(backend.invoke).toHaveBeenCalledWith("install_codex_market_plugin", { pluginId: "two", revision: "fixed-revision", executablePath: "", progress: expect.anything() }));
    expect(await screen.findByRole("button", { name: "卸载" })).toBeInTheDocument();
    expect(screen.getByText("已安装。请在桌面端连接自己的服务账号，再新建会话使用。")).toBeInTheDocument();
  });

  it("does not describe unknown plugin state as not installed", async () => {
    backend.invoke.mockImplementation((command: string) => {
      if (command === "list_codex_market_plugins") return Promise.resolve({
        source: "社区公开插件缓存", revision: "fixed-revision", plugins: [
          { id: "one", name: "notes", displayName: "Notes", description: "笔记", author: "Example", tags: [], skills: 1, requiresAuth: false, installed: null },
        ],
      });
      throw new Error("Unexpected command");
    });
    render(<CodexDesktopSettings />);
    fireEvent.click(screen.getByRole("button", { name: "管理插件" }));
    expect(await screen.findByText("Notes")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "启用后查看" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "启用插件目录" })).toBeEnabled();
    expect(screen.queryByRole("button", { name: "安装" })).not.toBeInTheDocument();
  });
});
