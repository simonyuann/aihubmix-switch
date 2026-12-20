import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import { useDesktopProgram, saveCodexProgram } from "@/hooks/useDesktopProgram";
import { HomeDesktopActions } from "./HomeDesktopActions";
import { useState } from "react";
import { Puzzle } from "lucide-react";
import { codexMarketError } from "@/lib/codexPluginMarket";
import { isLinux, isWindows } from "@/lib/platform";
import { Button } from "@/components/ui/button";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { CodexPluginMarketDialog } from "@/components/aihubmix/CodexPluginMarketDialog";
import {
  codexDesktop,
  useCodexDesktopPreferences,
  type CodexDesktopLaunchResult,
  type CodexDesktopPreferences,
} from "@/lib/codexDesktop";

function startMessage(
  result: CodexDesktopLaunchResult,
  preferences: CodexDesktopPreferences,
  t: TFunction,
  platform?: string,
): string {
  if (result.status === "already_running") {
    if (platform === "linux" || (!platform && isLinux()))
      return t("simple.exitCodex");
    return t("simple.quitFailed");
  }
  if (result.status === "not_installed") return t("simple.untrusted");
  if (result.status === "unsupported") return t("simple.unsupported");

  const pluginMessage =
    preferences.plugins && result.plugins === "skipped"
      ? t("simple.pluginSkipped")
      : preferences.plugins && result.plugins === "not_confirmed"
        ? t("simple.pluginUnknown")
        : "";
  if (preferences.language === "system") return pluginMessage;
  if (result.locale === "applied") {
    const languageMessage =
      preferences.language === "zh-CN"
        ? t("simple.chineseApplied")
        : t("simple.englishApplied");
    return [languageMessage, pluginMessage].filter(Boolean).join(" ");
  }
  return [result.message || t("simple.langUnknown"), pluginMessage]
    .filter(Boolean)
    .join(" ");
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
  const { t } = useTranslation();
  const [message, setMessage] = useState("");
  const [launching, setLaunching] = useState(false);
  const [pendingRestart, setPendingRestart] =
    useState<CodexDesktopPreferences | null>(null);

  const program = useDesktopProgram({
    name: "Codex",
    executablePath: preferences.executablePath,
    inspect: codexDesktop.status,
    canChoose: isWindows() || isLinux(),
    onChange: async (path) => {
      try {
        setMessage(await saveCodexProgram(path, t));
      } catch (error) {
        setMessage(
          typeof error === "string" ? error : t("simple.catalogFailed"),
        );
      }
    },
  });
  const { status } = program;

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
      setMessage(startMessage(result, selected, t, status?.platform));
      if (result.status === "not_installed") program.refresh();
    } catch (error) {
      const detail =
        typeof error === "string" && safeLaunchErrors.has(error)
          ? error
          : codexMarketError(error, t("simple.startFailed"));
      setMessage(detail);
    } finally {
      setLaunching(false);
    }
  }

  return (
    <>
      <ConfirmDialog
        isOpen={pendingRestart !== null}
        title={t("simple.restartTitle")}
        message={
          t("simple.restartWarning") +
          (status?.platform === "windows" ? t("simple.restartTray") : "")
        }
        confirmText={t("simple.confirmRestart")}
        cancelText={t("simple.cancel")}
        variant="info"
        onCancel={() => setPendingRestart(null)}
        onConfirm={() => {
          setPendingRestart(null);
          if (pendingRestart) void launch(pendingRestart);
        }}
      />
      <HomeDesktopActions
        name="Codex"
        program={program}
        busy={launching}
        busyLabel={t("simple.launching")}
        launchLabel={t("simple.launch", { name: "Codex" })}
        onLaunch={() => void launch()}
        onClearMessage={() => setMessage("")}
      >
        <CodexPluginMarketDialog>
          <Button
            variant="outline"
            disabled={launching || program.selecting}
            className="shrink-0"
          >
            <Puzzle className="h-4 w-4" aria-hidden="true" />
            {t("simple.plugins")}
          </Button>
        </CodexPluginMarketDialog>
      </HomeDesktopActions>
      {message && (
        <p role="status" className="aihub-tool-message text-caption text-fg-2">
          {message}
        </p>
      )}
    </>
  );
}
