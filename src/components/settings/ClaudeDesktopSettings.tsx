import { useTranslation } from "react-i18next";
import { useState } from "react";
import { DesktopProgramLocation } from "@/components/settings/DesktopProgramLocation";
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
import { ClaudeDesktopControls } from "@/components/aihubmix/ClaudeDesktopControls";
import {
  claudeDesktop,
  setClaudeDesktopPreferences,
  useClaudeDesktopPreferences,
  type ClaudeDesktopLanguage,
} from "@/lib/claudeDesktop";

export function ClaudeDesktopSettings() {
  const { t } = useTranslation();
  const preferences = useClaudeDesktopPreferences();
  const [error, setError] = useState("");
  function save(updates: Parameters<typeof setClaudeDesktopPreferences>[0]) {
    setError(
      setClaudeDesktopPreferences(updates) ? "" : t("simple.saveFailed"),
    );
  }
  return (
    <SettingsBlock title="Claude Desktop">
      <SettingsCard>
        <SettingsRow
          label={t("simple.claudeLanguage")}
          description={t("simple.nextLaunch", { name: "Claude Desktop" })}
          control={
            <Select
              value={preferences.language}
              onValueChange={(language) =>
                save({ language: language as ClaudeDesktopLanguage })
              }
            >
              <SelectTrigger
                className="h-8 w-[160px]"
                aria-label={t("simple.claudeLanguage")}
              >
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="zh-CN">
                  {t("settings.languageOptionChinese")}
                </SelectItem>
                <SelectItem value="system">
                  {t("simple.keepCurrent")}
                </SelectItem>
              </SelectContent>
            </Select>
          }
        />
        <DesktopProgramLocation
          name="Claude"
          executablePath={preferences.executablePath}
          inspect={claudeDesktop.status}
          onChange={(executablePath) => save({ executablePath })}
        />
        <div className="px-4 pb-4">
          <ClaudeDesktopControls showRestore />
          {error && (
            <p role="alert" className="mt-2 text-caption text-danger-text">
              {error}
            </p>
          )}
        </div>
      </SettingsCard>
    </SettingsBlock>
  );
}
