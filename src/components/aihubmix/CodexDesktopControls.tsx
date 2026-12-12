import { useEffect, useState } from "react";
import { LoaderCircle, Play, Puzzle } from "lucide-react";
import { codexMarketError } from "@/lib/codexPluginMarket";
import { isLinux } from "@/lib/platform";
import { Button } from "@/components/ui/button";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { CodexPluginMarketDialog } from "@/components/aihubmix/CodexPluginMarketDialog";
import {
  codexDesktop,
  useCodexDesktopPreferences,
  type CodexDesktopLaunchResult,
  type CodexDesktopPreferences,
  type CodexDesktopStatus,
} from "@/lib/codexDesktop";

function startMessage(
  result: CodexDesktopLaunchResult,
  preferences: CodexDesktopPreferences,
  platform?: string,
): string {
  if (result.status === "already_running") {
    if (platform === "linux" || (!platform && isLinux()))
      return "请保存工作并完全退出 Codex（包括托盘），再重新启动。";
    return "未能自动退出 Codex，请保存工作并手动退出后重试。";
  }
  if (result.status === "not_installed")
    return "未找到受信任的 Codex Desktop，请在设置中选择程序路径。";
  if (result.status === "unsupported")
    return "当前系统或 Codex 版本暂不支持从这里启动。";

  const pluginMessage =
    preferences.plugins && result.plugins === "skipped"
      ? "本次已跳过插件增强。请在插件管理中刷新列表后重试。"
      : preferences.plugins && result.plugins === "not_confirmed"
        ? "「公开」中的本机插件展示尚未确认。"
        : "";
  if (preferences.language === "system") return pluginMessage;
  if (result.locale === "applied") {
    const languageMessage =
      preferences.language === "zh-CN"
        ? "已确认 Codex 界面显示简体中文。"
        : "已确认 Codex 界面显示英文。";
    return languageMessage + pluginMessage;
  }
  return (
    (result.message || "界面语言未能确认，请在 Codex 中检查。") + pluginMessage
  );
}

const safeLaunchErrors = new Set([
  "无法访问桌面版内置 Node，请检查程序访问权限或从 AIHub 管理插件",
  "无法写入 AIHub 插件工具目录，请检查当前账户的写入权限",
  "Codex 启动组件不可用，请重新安装 AIHub。",
  "无法运行 Codex 启动组件，请检查执行权限。",
  "无法创建启动临时文件，请检查临时目录权限和磁盘空间。",
  "未能确认 Codex 启动状态，请先检查桌面和托盘，避免重复启动。",
  "Codex 启动超时，请检查桌面和托盘。",
  "Codex 启动后提前退出，请检查桌面程序。",
  "无法确认正在运行的 Codex 来源，请手动退出后重试。",
  "未检测到 Codex 主进程，请检查安装是否完整。",
  "Codex 进程已启动，但未检测到窗口，请检查桌面和托盘。",
  "无法准备 Codex 上传代理，请检查代理设置后重试。",
  "读取 Codex 模型目录超时，请检查所选程序后重试。",
  "Microsoft Store 版 Codex 使用默认数据目录。请在 AIHub 设置中恢复默认 Codex 目录，或选择独立安装的 Codex Desktop。",
  "未找到桌面插件启动入口，请在 Windows 设置中启用 ChatGPT 的应用执行别名，或从 AIHub 管理插件",
  "无法读取所选 Codex 的模型目录，请更新完整解压包后重试。",
  "无法读取 Codex 模型目录",
  "无法更新 Codex 模型目录",
  "无法保存 Codex 程序位置",
  "无法恢复 Codex 程序位置",
  "Codex 正在启动或复制，请稍候。",
  "插件目录正在更新，请稍后再启动 Codex。",
  "无法检查系统环境",
  "无法检查 Codex Desktop",
  "检查 Codex Desktop 超时",
  "无法确认 Codex 是否正在运行",
  "无法请求 Codex 正常退出",
  "所选 Codex 路径不可用，请在设置中重新选择程序",
  "无法分配本地调试端口",
  "无法分配独立的本地调试接口",
  "无法启动 Codex Desktop",
  "请在 Linux 图形桌面中启动 Codex。",
  "无法检查 Codex 运行状态",
  "当前桌面版缺少内置 Node，请更新桌面版或从 AIHub 管理插件",
  "插件安装组件未能准备好，请检查可用磁盘空间后重试",
  "无法为桌面程序准备插件工具路径",
  "无法更新启动状态",
]);

/** Desktop launch is explicit; merely configuring a provider does not start Codex. */
export function CodexDesktopControls() {
  const preferences = useCodexDesktopPreferences();
  const [status, setStatus] = useState<CodexDesktopStatus | null>(null);
  const [message, setMessage] = useState("");
  const [launching, setLaunching] = useState(false);
  const [pendingRestart, setPendingRestart] =
    useState<CodexDesktopPreferences | null>(null);

  useEffect(() => {
    let active = true;
    void codexDesktop.status(preferences.executablePath).then(
      (value) => {
        if (active) setStatus(value);
      },
      () => {
        if (active) setStatus(null);
      },
    );
    return () => {
      active = false;
    };
  }, [preferences.executablePath]);

  async function launch(confirmed?: CodexDesktopPreferences) {
    if (launching) return;
    setLaunching(true);
    setMessage("");
    try {
      const selected = confirmed ?? preferences;
      const result = await codexDesktop.launch(selected, !!confirmed);
      if (result.status === "confirm_restart") {
        setPendingRestart(selected);
        return;
      }
      setMessage(startMessage(result, selected, status?.platform));
      if (result.status === "started") {
        setStatus((old) => ({
          installed: true,
          running: true,
          platform: old?.platform ?? "",
        }));
      }
    } catch (error) {
      const detail =
        typeof error === "string" && safeLaunchErrors.has(error)
          ? error
          : codexMarketError(
              error,
              "启动失败，请检查 Codex Desktop 是否已安装后重试。",
            );
      setMessage(detail);
    } finally {
      setLaunching(false);
    }
  }

  const idle =
    status?.installed === false ? "未找到 Codex，请在设置中选择程序。" : "";

  return (
    <div className="mt-3 flex flex-wrap items-center gap-x-4 gap-y-2">
      <ConfirmDialog
        isOpen={pendingRestart !== null}
        title="重启 Codex？"
        message={
          "Codex 正在运行。重启会中断当前任务，请先保存工作。" +
          (status?.platform === "windows"
            ? "如关闭窗口后仍在托盘运行，将结束该副本的后台进程。"
            : "")
        }
        confirmText="确认重启"
        cancelText="取消"
        variant="info"
        onCancel={() => setPendingRestart(null)}
        onConfirm={() => {
          setPendingRestart(null);
          if (pendingRestart) void launch(pendingRestart);
        }}
      />
      {(message || idle) && (
        <p
          role="status"
          aria-live="polite"
          className="min-w-0 flex-1 text-caption text-fg-3"
        >
          {message || idle}
        </p>
      )}
      <Button
        onClick={() => void launch()}
        disabled={launching}
        className="shrink-0"
      >
        {launching ? (
          <LoaderCircle
            aria-hidden="true"
            className="h-4 w-4 animate-spin motion-reduce:animate-none"
          />
        ) : (
          <Play aria-hidden="true" className="h-4 w-4" />
        )}
        {launching ? "正在启动" : "启动 Codex"}
      </Button>
      <CodexPluginMarketDialog>
        <Button variant="outline" disabled={launching} className="shrink-0">
          <Puzzle className="h-4 w-4" aria-hidden="true" />
          管理插件
        </Button>
      </CodexPluginMarketDialog>
    </div>
  );
}
