import { CodexQuotaProtectionSettings } from "@/components/settings/CodexQuotaProtectionSettings";
import { useTranslation } from "react-i18next";
import { ChevronRight, Monitor, Moon, Sun } from "lucide-react";
import type { SettingsFormState } from "@/hooks/useSettings";
import { LANGUAGES, type Language } from "@/i18n/languages";
import { useTheme } from "@/components/theme-provider";
import { SegmentedControl } from "@/components/ui/segmented-control";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Button } from "@/components/ui/button";
import { isLinux, isMac } from "@/lib/platform";
import {
  setDensity,
  setZoom,
  useInterfacePrefs,
  ZOOM_LEVELS,
  type Density,
  type ZoomLevel,
} from "@/lib/interfacePrefs";
import { TerminalSelect } from "@/components/settings/TerminalSettings";
import { CodexDesktopSettings } from "@/components/settings/CodexDesktopSettings";
import { ClaudeDesktopSettings } from "@/components/settings/ClaudeDesktopSettings";
import {
  setAdvancedInterface,
  useAdvancedInterface,
} from "@/lib/interfaceMode";
import {
  SettingsBlock,
  SettingsCard,
  SettingsRow,
  SettingsSwitchRow,
} from "@/components/settings/SettingsLayout";

interface GeneralSectionProps {
  view?: "general" | "advanced" | "full";
  appsUpdateAvailable?: boolean;
  dedicatedClient?: boolean;
  settings: SettingsFormState;
  onAutoSave: (updates: Partial<SettingsFormState>) => Promise<boolean>;
  onOpenApps: () => void;
}

export function GeneralSection({
  settings,
  onAutoSave,
  onOpenApps,
  dedicatedClient = false,
  view = "full",
  appsUpdateAvailable,
}: GeneralSectionProps) {
  const { t } = useTranslation();
  const { theme, setTheme } = useTheme();
  const advancedInterface = useAdvancedInterface();
  const { density, zoom } = useInterfacePrefs();

  const workspace = (
    <SettingsBlock title={t("simple.workspace")}>
      <SettingsCard>
        <SettingsSwitchRow
          label={t("simple.expert")}
          description={t(
            advancedInterface ? "simple.expertOn" : "simple.expertOff",
          )}
          checked={advancedInterface}
          onCheckedChange={setAdvancedInterface}
        />
        {advancedInterface && (
          <SettingsSwitchRow
            label={t("simple.providers")}
            description={t("simple.providersHelp")}
            checked={settings.enableOtherProviders ?? false}
            onCheckedChange={(enableOtherProviders) =>
              void onAutoSave({ enableOtherProviders })
            }
          />
        )}
      </SettingsCard>
    </SettingsBlock>
  );
  const quotaRows = (
    <>
      <SettingsRow
        label={t("settings.general.quotaDisplay")}
        help={{
          title: t("settings.general.quotaDisplay"),
          body: t("settings.general.quotaDisplayHelp"),
        }}
        control={
          <SegmentedControl
            size="sm"
            aria-label={t("settings.general.quotaDisplay")}
            value={settings.quotaDisplay ?? "left"}
            onValueChange={(value) => void onAutoSave({ quotaDisplay: value })}
            items={[
              {
                value: "left",
                label: t("settings.general.quotaDisplayLeft"),
              },
              {
                value: "used",
                label: t("settings.general.quotaDisplayUsed"),
              },
            ]}
          />
        }
      />
      <SettingsRow
        label={t("settings.general.quotaPaceDisplay")}
        help={{
          title: t("settings.general.quotaPaceDisplay"),
          body: t("settings.general.quotaPaceDisplayHelp"),
        }}
        control={
          <Select
            value={settings.quotaPaceDisplay ?? "all"}
            onValueChange={(value) =>
              void onAutoSave({
                quotaPaceDisplay: value as NonNullable<
                  SettingsFormState["quotaPaceDisplay"]
                >,
              })
            }
          >
            <SelectTrigger
              className="w-[160px]"
              aria-label={t("settings.general.quotaPaceDisplay")}
            >
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="all">
                {t("settings.general.quotaPaceDisplayAll")}
              </SelectItem>
              <SelectItem value="tray">
                {t("settings.general.quotaPaceDisplayTray")}
              </SelectItem>
              <SelectItem value="main">
                {t("settings.general.quotaPaceDisplayMain")}
              </SelectItem>
              <SelectItem value="off">
                {t("settings.general.quotaPaceDisplayOff")}
              </SelectItem>
            </SelectContent>
          </Select>
        }
      />
    </>
  );
  const terminal = (
    <SettingsRow
      label={t("settings.terminal.title")}
      description={view === "advanced" ? t("simple.terminalScope") : undefined}
      help={{
        title: t("settings.terminal.title"),
        body: dedicatedClient
          ? t("simple.terminalScope")
          : t("settings.general.terminalHelp"),
      }}
      control={
        <TerminalSelect
          className="h-8 w-[160px]"
          value={settings.preferredTerminal}
          onChange={(terminal) =>
            void onAutoSave({ preferredTerminal: terminal })
          }
        />
      }
    />
  );
  const updates = (
    <SettingsBlock
      title={t("settings.general.updates")}
      actions={
        view === "advanced" && (
          <Button variant="ghost" size="compact" onClick={onOpenApps}>
            {appsUpdateAvailable && (
              <span
                className="h-2 w-2 rounded-full bg-action"
                aria-label={t("simple.appsUpdate")}
              />
            )}
            {t("settings.general.goToApps")}{" "}
            <ChevronRight className="h-3.5 w-3.5" />
          </Button>
        )
      }
    >
      <SettingsCard>
        <SettingsSwitchRow
          label={
            view === "full"
              ? t("settings.general.checkToolUpdates")
              : t("simple.cliUpdates")
          }
          description={view === "advanced" ? t("simple.cliHelp") : undefined}
          help={{
            title: t("settings.general.checkToolUpdates"),
            body: t(
              view === "advanced"
                ? "simple.cliHelp"
                : "settings.general.checkToolUpdatesHelp",
            ),
          }}
          checked={settings.checkToolUpdatesOnStartup ?? false}
          onCheckedChange={(value) =>
            void onAutoSave({ checkToolUpdatesOnStartup: value })
          }
        />
      </SettingsCard>
    </SettingsBlock>
  );

  if (view === "advanced") {
    return (
      <>
        {workspace}
        <SettingsBlock title={t("simple.officialQuota")}>
          <p className="text-caption text-fg-2">{t("simple.officialScope")}</p>
          <SettingsCard>
            <CodexQuotaProtectionSettings
              settings={settings}
              onChange={onAutoSave}
            />
          </SettingsCard>
        </SettingsBlock>
        <SettingsBlock title={t("simple.quotaTitle")}>
          <p className="text-caption text-fg-2">{t("simple.quotaScope")}</p>
          <SettingsCard>{quotaRows}</SettingsCard>
        </SettingsBlock>
        <SettingsBlock title={t("simple.commandLine")}>
          <SettingsCard>{terminal}</SettingsCard>
        </SettingsBlock>
        {updates}
      </>
    );
  }

  return (
    <>
      {view === "full" && workspace}
      <SettingsBlock title={t("settings.general.appearance")}>
        <SettingsCard>
          <SettingsRow
            label={t("settings.language")}
            control={
              <Select
                value={settings.language}
                onValueChange={(value) =>
                  void onAutoSave({ language: value as Language })
                }
              >
                <SelectTrigger
                  className="w-[160px]"
                  aria-label={t("settings.language")}
                >
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {LANGUAGES.map((language) => (
                    <SelectItem key={language.id} value={language.id}>
                      {t(language.labelKey)}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            }
          />
          <SettingsRow
            label={t("settings.theme")}
            control={
              <SegmentedControl
                size="sm"
                aria-label={t("settings.theme")}
                value={theme}
                onValueChange={setTheme}
                items={[
                  {
                    value: "system",
                    label: t("settings.themeSystem"),
                    icon: Monitor,
                  },
                  {
                    value: "light",
                    label: t(
                      view === "general"
                        ? "simple.light"
                        : "settings.themeLight",
                    ),
                    icon: Sun,
                  },
                  {
                    value: "dark",
                    label: t(
                      view === "general" ? "simple.dark" : "settings.themeDark",
                    ),
                    icon: Moon,
                  },
                ]}
              />
            }
          />
          {view === "full" && quotaRows}
          <SettingsRow
            label={t("settings.general.density")}
            help={{
              title: t("settings.general.density"),
              body: t("settings.general.densityHelp"),
            }}
            control={
              <SegmentedControl<Density>
                size="sm"
                aria-label={t("settings.general.density")}
                value={density}
                onValueChange={setDensity}
                items={[
                  {
                    value: "compact",
                    label: t("settings.general.densityCompact"),
                  },
                  {
                    value: "comfortable",
                    label: t("settings.general.densityComfortable"),
                  },
                ]}
              />
            }
          />
          <SettingsRow
            label={t("settings.general.zoom")}
            help={{
              title: t("settings.general.zoom"),
              body: t("settings.general.zoomHelp", {
                shortcut: isMac() ? "⌘" : "Ctrl",
              }),
            }}
            control={
              <SegmentedControl<`${ZoomLevel}`>
                size="sm"
                aria-label={t("settings.general.zoom")}
                value={`${zoom}`}
                onValueChange={(value) => setZoom(Number(value) as ZoomLevel)}
                items={ZOOM_LEVELS.map((level) => ({
                  value: `${level}` as const,
                  label: `${Math.round(level * 100)}%`,
                }))}
              />
            }
          />
        </SettingsCard>
      </SettingsBlock>

      {view === "full" && (
        <>
          <CodexDesktopSettings />
          <ClaudeDesktopSettings />
        </>
      )}

      {advancedInterface && (
        <SettingsBlock title={t("settings.general.sidebarAndHeader")}>
          <SettingsCard>
            <SettingsRow
              label={t("settings.general.visibleApps")}
              control={
                <Button variant="quiet" size="compact" onClick={onOpenApps}>
                  {t("settings.general.goToApps")}
                  <ChevronRight className="h-3.5 w-3.5" />
                </Button>
              }
            />
            {!dedicatedClient && (
              <>
                <SettingsSwitchRow
                  label={t("settings.appVisibility.showProfileSwitcher")}
                  help={{
                    title: t("settings.appVisibility.showProfileSwitcher"),
                    body: t(
                      "settings.appVisibility.showProfileSwitcherDescription",
                    ),
                  }}
                  checked={settings.showProfileSwitcher ?? false}
                  onCheckedChange={(value) =>
                    void onAutoSave({ showProfileSwitcher: value })
                  }
                />
                <SettingsSwitchRow
                  label={t("settings.appVisibility.showProviderSearch")}
                  help={{
                    title: t("settings.appVisibility.showProviderSearch"),
                    body: t(
                      "settings.appVisibility.showProviderSearchDescription",
                    ),
                  }}
                  checked={settings.showProviderSearch ?? true}
                  onCheckedChange={(value) =>
                    void onAutoSave({ showProviderSearch: value })
                  }
                />
              </>
            )}
          </SettingsCard>
        </SettingsBlock>
      )}

      {view === "full" && updates}
      <SettingsBlock
        title={t(
          view === "general"
            ? "simple.startupTray"
            : "settings.general.windowAndTerminal",
        )}
      >
        <SettingsCard>
          <SettingsSwitchRow
            label={t("settings.launchOnStartup")}
            checked={!!settings.launchOnStartup}
            onCheckedChange={(value) =>
              void onAutoSave({ launchOnStartup: value })
            }
          />
          <SettingsSwitchRow
            label={t("settings.silentStartup")}
            description={t("settings.silentStartupDescription")}
            checked={!!settings.silentStartup}
            onCheckedChange={(value) =>
              void onAutoSave({ silentStartup: value })
            }
          />
          <SettingsSwitchRow
            label={t("settings.minimizeToTray")}
            help={{
              title: t("settings.minimizeToTray"),
              body: t("settings.general.minimizeToTrayHelp"),
            }}
            checked={settings.minimizeToTrayOnClose}
            onCheckedChange={(value) =>
              void onAutoSave({ minimizeToTrayOnClose: value })
            }
          />
          {/* Linux（AppIndicator）只能出原生菜单，没得选 */}
          {!isLinux() && (
            <SettingsRow
              label={t("settings.general.trayStyle")}
              help={{
                title: t("settings.general.trayStyle"),
                body: t("settings.general.trayStyleHelp"),
              }}
              control={
                <SegmentedControl
                  size="sm"
                  aria-label={t("settings.general.trayStyle")}
                  value={settings.nativeTrayMenu ? "menu" : "panel"}
                  onValueChange={(value) =>
                    void onAutoSave({ nativeTrayMenu: value === "menu" })
                  }
                  items={[
                    {
                      value: "panel",
                      label: t("settings.general.trayStylePanel"),
                    },
                    {
                      value: "menu",
                      label: t("settings.general.trayStyleMenu"),
                    },
                  ]}
                />
              }
            />
          )}
          {isLinux() && (
            <SettingsSwitchRow
              label={t("settings.useAppWindowControls")}
              help={{
                title: t("settings.useAppWindowControls"),
                body: t("settings.useAppWindowControlsDescription"),
              }}
              checked={!!settings.useAppWindowControls}
              onCheckedChange={(value) =>
                void onAutoSave({ useAppWindowControls: value })
              }
            />
          )}
          {view === "full" && terminal}
        </SettingsCard>
      </SettingsBlock>
    </>
  );
}
