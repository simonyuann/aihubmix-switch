import { isKnownAppId } from "@/config/appSpecs";
import type { AppId } from "@/lib/api";
import {
  readLocalPreference,
  writeLocalPreference,
} from "@/lib/localPreferences";

/**
 * 主窗口的导航模型（v7）：侧栏选一个应用或一个全局页；设置单独占一屏。
 *
 * - 应用页：点侧栏应用行进入供应商页；OpenClaw、Hermes 在页头下用分段控件切到自己的专属页。
 * - 全局页：用量统计、授权中心、MCP、Skills、插件、提示词、会话、应用（安装与显示），每样只出现一次。
 * - 设置：侧栏换成设置目录，6 个分组。
 */

export type AppPage =
  | "providers"
  | "workspace"
  | "openclawConfig"
  | "hermesMemory";

export type GlobalPage =
  | "aihubmix"
  | "announcements"
  | "help"
  | "usage"
  | "auth"
  | "mcp"
  | "skills"
  | "skillsDiscovery"
  | "plugins"
  | "prompts"
  | "sessions"
  | "apps";

export type View = AppPage | GlobalPage | "settings";

export type SettingsSection =
  | "general"
  | "appConfig"
  | "routing"
  | "network"
  | "data"
  | "about";

export const SETTINGS_SECTIONS: SettingsSection[] = [
  "general",
  "appConfig",
  "routing",
  "network",
  "data",
  "about",
];

const APP_PAGES: AppPage[] = [
  "providers",
  "workspace",
  "openclawConfig",
  "hermesMemory",
];

const GLOBAL_PAGES: GlobalPage[] = [
  "aihubmix",
  "announcements",
  "help",
  "usage",
  "auth",
  "mcp",
  "skills",
  "skillsDiscovery",
  "plugins",
  "prompts",
  "sessions",
  "apps",
];

const VIEW_STORAGE_KEY = "cc-switch-last-view";
const ADVANCED_APP_KEY = "cc-switch-last-app";
const SIMPLE_APP_KEY = "aihubmix:active-tool";

/** 旧版视图名 → 新视图（OpenClaw 的三个配置页合成了一个）。 */
const LEGACY_VIEWS: Record<string, View> = {
  openclawEnv: "openclawConfig",
  openclawTools: "openclawConfig",
  openclawAgents: "openclawConfig",
};

export function isAppPage(view: View): view is AppPage {
  return (APP_PAGES as string[]).includes(view);
}

export function parseView(value: string | null | undefined): View | null {
  if (!value) return null;
  if (Object.prototype.hasOwnProperty.call(LEGACY_VIEWS, value)) {
    return LEGACY_VIEWS[value];
  }
  if (value === "settings") return "settings";
  if ((APP_PAGES as string[]).includes(value)) return value as AppPage;
  if ((GLOBAL_PAGES as string[]).includes(value)) return value as GlobalPage;
  return null;
}

/** 应用专属页只对它所属的应用成立；换了应用就回到供应商页。 */
export function appPageBelongsTo(page: AppPage, app: AppId): boolean {
  switch (page) {
    case "providers":
      return true;
    case "workspace":
    case "openclawConfig":
      return app === "openclaw";
    case "hermesMemory":
      return app === "hermes";
  }
}

function appKey(advanced: boolean) {
  return advanced ? ADVANCED_APP_KEY : SIMPLE_APP_KEY;
}

export function readStoredApp(advanced: boolean): AppId {
  const saved = readLocalPreference(appKey(advanced));
  if (isKnownAppId(saved)) return saved;
  return advanced ? "claude" : "codex";
}

export function storeApp(advanced: boolean, app: AppId) {
  writeLocalPreference(appKey(advanced), app);
}

export function readStoredView(): View {
  return parseView(readLocalPreference(VIEW_STORAGE_KEY)) ?? "providers";
}

export function storeView(view: View) {
  writeLocalPreference(VIEW_STORAGE_KEY, view);
}

/** 提示词、会话页在 Claude Desktop 上看的是 Claude Code 的内容（两者共用）。 */
export function sharedFeatureAppOf(app: AppId): AppId {
  return app === "claude-desktop" ? "claude" : app;
}
