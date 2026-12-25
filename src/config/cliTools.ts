import type { AppId } from "@/lib/api/types";
import { APP_DISPLAY_NAME } from "./appConfig";
import type { QoderTool } from "./qoder";

/** 键按后端工具探测顺序排列。两个 Qoder 版本共用一行，桌面专用应用没有 CLI。 */
export const TOOL_APP_IDS = {
  claude: "claude",
  codex: "codex",
  gemini: "gemini",
  grok: "grokbuild",
  opencode: "opencode",
  openclaw: "openclaw",
  hermes: "hermes",
  pi: "pi",
  mcode: "mcode",
  kimi: "kimi",
  dsh: "dsh",
  agy: "agy",
  omp: "omp",
  copilot: "copilot",
  codebuddy: "codebuddy",
  qoder: "qoder",
  qodercn: "qoder",
} as const satisfies Record<string, AppId>;

export type ToolName = keyof typeof TOOL_APP_IDS;
type CliAppId = (typeof TOOL_APP_IDS)[ToolName];
export const TOOL_NAMES: readonly ToolName[] = Object.keys(
  TOOL_APP_IDS,
) as ToolName[];

const CLI_TOOL_BY_APP = Object.fromEntries(
  TOOL_NAMES.filter((tool) => TOOL_APP_IDS[tool] !== "qoder").map((tool) => [
    TOOL_APP_IDS[tool],
    tool,
  ]),
) as Record<Exclude<CliAppId, "qoder">, ToolName>;

export function cliToolForApp(app: CliAppId, qoderTool: QoderTool): ToolName {
  return app === "qoder" ? qoderTool : CLI_TOOL_BY_APP[app];
}

/** 工具消息区分 CLI 和桌面版，也要区分两个 Qoder 安装。 */
export function toolDisplayName(tool: string): string {
  if (tool === "agy") return "Antigravity CLI";
  if (tool === "qodercn") return "Qoder CLI CN";
  if (!Object.prototype.hasOwnProperty.call(TOOL_APP_IDS, tool)) return tool;
  return APP_DISPLAY_NAME[TOOL_APP_IDS[tool as ToolName]];
}
