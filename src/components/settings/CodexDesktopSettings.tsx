import { useTranslation } from "react-i18next";
import { saveCodexProgram } from "@/hooks/useDesktopProgram";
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
  const { t } = useTranslation();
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
    setError(setCodexDesktopPreferences(updates) ? "" : t("simple.saveFailed"));
  }

  async function selectProgram(executablePath: string) {
    if (gate.current) return;
    gate.current = true;
    setSyncingModels(true);
    setError("");
    setNotice("");
    try {
      setNotice(await saveCodexProgram(executablePath, t));
    } catch (cause) {
      setError(typeof cause === "string" ? cause : t("simple.catalogFailed"));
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
        setNotice(t("simple.copySaved", { path: executablePath }));
      } else {
        await codexDesktop.selectInstallation(executablePath);
        if (setCodexDesktopPreferences({ executablePath })) {
          setNotice(t("simple.copySwitched", { path: executablePath }));
        } else {
          setError(t("simple.copySaveFailed", { path: executablePath }));
        }
      }
    } catch (cause) {
      const message =
        typeof cause === "string" ? cause : t("simple.copyFailed");
      setError(
        copiedPath
          ? t("simple.copyCatalogFailed", { path: copiedPath, message })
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
        setError(t("simple.saveFailed"));
      } else {
        if (!plugins) {
          try {
            await codexPluginMarket.disable();
          } catch {
            setCleanupPending(true);
            setError(t("simple.marketPending"));
            return;
          }
        }
        setCleanupPending(false);
        const enabledMessage = t("simple.marketOn");
        setNotice(plugins ? enabledMessage : t("simple.marketOff"));
      }
    } catch (cause) {
      setError(codexMarketError(cause, t("simple.marketFailed")));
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
            label={t("simple.migrate")}
            description={t("simple.migrateHelp")}
            control={
              <Button
                variant="outline"
                size="compact"
                disabled={copying || pluginsBusy || syncingModels}
                onClick={() => void copyInstallation()}
              >
                {copying ? t("simple.copying") : t("simple.copy")}
              </Button>
            }
          />
        )}
        <SettingsRow
          label={t("simple.codexLanguage")}
          description={t("simple.nextLaunch", { name: "Codex" })}
          control={
            <Select
              value={preferences.language}
              onValueChange={(value) =>
                save({ language: value as CodexDesktopLanguage })
              }
            >
              <SelectTrigger
                className="h-8 w-[160px]"
                aria-label={t("simple.codexLanguage")}
              >
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="zh-CN">
                  {t("settings.languageOptionChinese")}
                </SelectItem>
                <SelectItem value="en-US">English</SelectItem>
                <SelectItem value="system">
                  {t("simple.keepCurrent")}
                </SelectItem>
              </SelectContent>
            </Select>
          }
        />
        <SettingsRow
          label={t("simple.market")}
          control={
            <>
              <CodexPluginMarketDialog>
                <Button
                  variant="outline"
                  size="compact"
                  disabled={pluginsBusy || copying || syncingModels}
                >
                  {t("simple.plugins")}
                </Button>
              </CodexPluginMarketDialog>
              <Switch
                aria-label={t("simple.market")}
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
          {t("simple.readingCatalog")}
        </p>
      )}
      {enablingPlugins && (
        <p role="status" className="text-caption text-fg-2">
          {t("simple.enablingPlugins")}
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
          {t("simple.retryRemove")}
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
