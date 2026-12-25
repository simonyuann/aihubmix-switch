import type { AppId } from "@/lib/api/types";
import type { VisibleApps } from "@/types";
import { APP_IDS, isKnownAppId } from "./appSpecs";

/** 应用全名使用品牌原文，应用顺序由 APP_IDS 决定。 */
export const APP_DISPLAY_NAME: Record<AppId, string> = {
  claude: "Claude Code",
  "claude-desktop": "Claude Desktop",
  codex: "Codex",
  gemini: "Gemini CLI",
  grokbuild: "Grok Build",
  opencode: "OpenCode",
  openclaw: "OpenClaw",
  hermes: "Hermes",
  pi: "Pi",
  mcode: "MiniMax Code",
  kimi: "Kimi Code",
  dsh: "DeepSeek Harness",
  agy: "Antigravity",
  omp: "Oh My Pi",
  copilot: "GitHub Copilot CLI",
  workbuddy: "WorkBuddy",
  codebuddy: "CodeBuddy CLI",
  zcode: "ZCode",
  qoder: "Qoder CLI",
};

export function appDisplayName(appId: string): string {
  return isKnownAppId(appId) ? APP_DISPLAY_NAME[appId] : appId;
}

/** 代理通知和深链导入沿用较短的产品名。 */
export function getAppLabel(appId: string): string {
  switch (appId) {
    case "claude":
      return "Claude";
    case "gemini":
      return "Gemini";
    case "copilot":
      return "Copilot CLI";
    default:
      return appDisplayName(appId);
  }
}

export const DEFAULT_VISIBLE_APPS = Object.fromEntries(
  APP_IDS.map((app) => [app, true]),
) as VisibleApps;

/**
 * 应用页和侧栏的应用顺序：先按用户拖出来的顺序（`settings.appOrder`，不认识的 ID 忽略），
 * 没在里面的应用（比如新版本加的）插回默认顺序里它前一个应用的后面。
 */
export function orderAppIds(
  saved: readonly string[] | undefined,
  defaults: readonly AppId[] = APP_IDS,
): AppId[] {
  if (!saved?.length) return [...defaults];
  const ordered: AppId[] = [];
  for (const id of saved) {
    if (isKnownAppId(id) && !ordered.includes(id)) {
      ordered.push(id);
    }
  }
  defaults.forEach((app, index) => {
    if (ordered.includes(app)) return;
    const previous = defaults
      .slice(0, index)
      .reverse()
      .find((id) => ordered.includes(id));
    ordered.splice(previous ? ordered.indexOf(previous) + 1 : 0, 0, app);
  });
  return ordered;
}

export function usesGeminiStyleForm(appId: string): boolean {
  return appId === "gemini" || appId === "agy";
}
