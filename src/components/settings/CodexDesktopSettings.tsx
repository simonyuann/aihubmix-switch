import { useRef, useState } from "react";
import { DesktopProgramLocation } from "@/components/settings/DesktopProgramLocation";
import { settingsApi } from "@/lib/api/settings";
import { isLinux, isWindows } from "@/lib/platform";
import { Button } from "@/components/ui/button";
import { Switch } from "@/components/ui/switch";
import {
  CodexPluginMarketDialog,
  useMarketInstalling,
} from "@/components/aihubmix/CodexPluginMarketDialog";
import { codexMarketError, codexPluginMarket } from "@/lib/codexPluginMarket";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import {
  SettingsBlock,
  SettingsCard,
  SettingsRow,
} from "@/components/settings/SettingsLayout";
import {
  codexDesktop,
  getCodexDesktopPreferences,
  setCodexDesktopPreferences,
  useCodexDesktopPreferences,
  type CodexDesktopLanguage,
} from "@/lib/codexDesktop";

export function CodexDesktopSettings() {
  const preferences = useCodexDesktopPreferences();
  const installing = useMarketInstalling();
  const [error, setError] = useState("");
  const [pluginsBusy, setPluginsBusy] = useState(false);
  const [cleanupPending, setCleanupPending] = useState(false);
  const [copying, setCopying] = useState(false);
  const [syncingModels, setSyncingModels] = useState(false);
  const [enablingPlugins, setEnablingPlugins] = useState(false);
  const [notice, setNotice] = useState("");
  const gate = useRef(false);

  function save(updates: Parameters<typeof setCodexDesktopPreferences>[0]) {
    setError(
      setCodexDesktopPreferences(updates) ? "" : "偏好保存失败，请重试。",
    );
  }

  async function selectProgram(executablePath: string) {
    if (gate.current) return;
    gate.current = true;
    setSyncingModels(true);
    setError("");
    setNotice("");
    try {
      const context = await codexDesktop.selectInstallation(executablePath);
      if (setCodexDesktopPreferences({ executablePath })) {
        if (context?.storeActivation) {
          setNotice(
            "已选择 Microsoft Store 版 Codex。下次启动将由 Windows 直接打开，无需复制程序。",
          );
          return;
        }
        const window =
          context?.model && context.contextWindow
            ? `当前 ${context.model} 的窗口为 ${(context.contextWindow / 1000).toLocaleString()}K。`
            : "";
        setNotice(
          `程序位置和模型目录已更新。${window}请完全退出 Codex 后重新启动。`,
        );
      } else setError("偏好保存失败，请重试。");
    } catch (cause) {
      setError(
        typeof cause === "string" ? cause : "无法更新 Codex 模型目录，请重试。",
      );
    } finally {
      gate.current = false;
      setSyncingModels(false);
    }
  }

  async function copyInstallation() {
    if (gate.current) return;
    gate.current = true;
    setCopying(true);
    setError("");
    setNotice("");
    const sourcePath = preferences.executablePath;
    let copiedPath: string | null = null;
    try {
      const destination = await settingsApi.pickDirectory();
      if (!destination) return;
      const executablePath = await codexDesktop.copyInstallation(
        sourcePath,
        destination,
      );
      copiedPath = executablePath;
      if (getCodexDesktopPreferences().executablePath !== sourcePath) {
        setNotice(
          `副本已保存到 ${executablePath}。当前程序位置已变更，可手动选择副本。`,
        );
      } else {
        await codexDesktop.selectInstallation(executablePath);
        if (setCodexDesktopPreferences({ executablePath })) {
          setNotice(
            `已切换到 ${executablePath}。下次从 AIHub 启动时会使用此副本。`,
          );
        } else {
          setError(
            `副本已保存到 ${executablePath}，程序路径保存失败，请在设置中选择该程序。`,
          );
        }
      }
    } catch (cause) {
      const message =
        typeof cause === "string" ? cause : "无法复制 Codex 程序，请重试。";
      setError(
        copiedPath
          ? `副本已保存到 ${copiedPath}，模型目录未更新。${message}`
          : message,
      );
    } finally {
      setCopying(false);
      gate.current = false;
    }
  }

  async function togglePlugins(plugins: boolean) {
    if (gate.current) return;
    gate.current = true;
    setPluginsBusy(true);
    setEnablingPlugins(plugins);
    setError("");
    setNotice("");
    try {
      if (plugins) await codexPluginMarket.enable();
      if (!setCodexDesktopPreferences({ plugins })) {
        setError("偏好保存失败，请重试。");
      } else {
        if (!plugins) {
          try {
            await codexPluginMarket.disable();
          } catch {
            setCleanupPending(true);
            setError("AIHub 已关闭插件增强，Codex 中的市场注册尚未移除。");
            return;
          }
        }
        setCleanupPending(false);
        const enabledMessage =
          "插件市场已开启。从 AIHub 启动桌面端后，可在「插件 → 公开」按需安装。";
        setNotice(plugins ? enabledMessage : "插件市场已关闭。");
      }
    } catch (cause) {
      setError(
        codexMarketError(
          cause,
          "操作未能确认，请检查网络和 Codex 安装状态后重试。",
        ),
      );
    } finally {
      gate.current = false;
      setPluginsBusy(false);
      setEnablingPlugins(false);
    }
  }

  return (
    <SettingsBlock title="Codex Desktop">
      <SettingsCard>
        <DesktopProgramLocation
          name="Codex"
          executablePath={preferences.executablePath}
          inspect={codexDesktop.status}
          onChange={selectProgram}
          canChoose={isWindows() || isLinux()}
        />
        {isWindows() && (
          <SettingsRow
            label="程序迁移"
            description="在选定文件夹中创建 Codex 副本。复制成功后，启动和插件管理会使用副本。"
            control={
              <Button
                variant="outline"
                size="compact"
                disabled={copying || pluginsBusy || syncingModels}
                onClick={() => void copyInstallation()}
              >
                {copying ? "正在准备副本…" : "复制到可写目录"}
              </Button>
            }
          />
        )}
        <SettingsRow
          label="Codex 界面语言"
          control={
            <Select
              value={preferences.language}
              onValueChange={(value) =>
                save({ language: value as CodexDesktopLanguage })
              }
            >
              <SelectTrigger
                className="h-8 w-[160px]"
                aria-label="Codex 界面语言"
              >
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="zh-CN">简体中文</SelectItem>
                <SelectItem value="en-US">English</SelectItem>
                <SelectItem value="system">保留原设置</SelectItem>
              </SelectContent>
            </Select>
          }
        />
        <SettingsRow
          label="插件市场"
          control={
            <>
              <CodexPluginMarketDialog>
                <Button
                  variant="outline"
                  size="compact"
                  disabled={pluginsBusy || copying || syncingModels}
                >
                  管理插件
                </Button>
              </CodexPluginMarketDialog>
              <Switch
                aria-label="插件市场"
                checked={preferences.plugins}
                onCheckedChange={(plugins) => void togglePlugins(plugins)}
                disabled={installing || pluginsBusy || copying || syncingModels}
              />
            </>
          }
        />
      </SettingsCard>
      {syncingModels && (
        <p role="status" className="text-caption text-fg-2">
          正在读取所选 Codex 的模型目录…
        </p>
      )}
      {enablingPlugins && (
        <p role="status" className="text-caption text-fg-2">
          正在启用插件目录…
        </p>
      )}
      {error && (
        <p role="alert" className="break-all text-caption text-destructive">
          {error}
        </p>
      )}
      {cleanupPending && !preferences.plugins && (
        <Button
          variant="outline"
          size="compact"
          disabled={installing || pluginsBusy || copying || syncingModels}
          onClick={() => void togglePlugins(false)}
        >
          重试移除市场注册
        </Button>
      )}
      {notice && (
        <p role="status" className="break-all text-caption text-fg-3">
          {notice}
        </p>
      )}
    </SettingsBlock>
  );
}
