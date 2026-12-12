import { Channel, invoke } from "@tauri-apps/api/core";
import { getCodexDesktopPreferences } from "@/lib/codexDesktop";
import { isWindows } from "@/lib/platform";

export interface CodexMarketProgress {
  phase: "checking" | "downloading" | "verifying" | "registering";
  downloaded: number;
  total: number;
  channelId?: number;
}

export function codexMarketError(error: unknown, fallback: string) {
  const code =
    typeof error === "string"
      ? error
      : error instanceof Error
        ? error.message
        : "";
  if (code === "CODEX_MARKET_RATE_LIMITED")
    return "插件目录访问暂时达到次数限制，请稍后再试。";
  if (code === "CODEX_MARKET_GIT_NETWORK_ERROR")
    return "无法连接 GitHub 下载插件，请检查网络或代理设置后重试。";
  switch (code) {
    case "CODEX_MARKET_PROVIDER_MISSING":
      return "Codex 配置中的模型供应商不存在，请在 AIHub 重新选择供应商后刷新列表。";
    case "CODEX_MARKET_CONFIG_INVALID":
      return "Codex 无法加载配置，请检查 config.toml 的格式后刷新列表。";
    case "CODEX_MARKET_MANIFEST_MISSING":
      return "Codex 找不到 AIHub 社区插件清单，自动恢复未完成。请检查插件目录后刷新列表。";
    case "CODEX_MARKET_MANIFEST_INVALID":
      return "社区插件清单损坏，自动恢复未完成。请检查目录权限和网络后刷新列表。";
    case "CODEX_MARKET_LIST_FAILED":
      return "Codex 无法列出本机插件市场，请检查 Codex 配置后刷新列表。";
    case "CODEX_MARKET_INSTALLED_FAILED":
      return "已找到 AIHub 插件目录，但 Codex 无法列出已安装插件。请稍后刷新列表。";
    case "插件市场目录不存在":
      return "AIHub 插件目录已丢失，请检查 AIHub 数据目录是否被移动。";
    case "无法读取插件市场状态":
    case "无法读取已安装插件状态":
    case "Codex 返回的插件状态无法识别":
      return "无法识别 Codex 返回的插件列表，请检查所选 Codex 版本后刷新列表。";
    case "CODEX_MARKET_CLI_DENIED":
      return isWindows()
        ? "Windows 拒绝访问 Codex 插件管理器。请检查所选程序的执行权限，或在 Codex Desktop 设置中选择「复制到可写目录」。"
        : "无法访问 Codex 插件管理器，请检查所选程序的执行权限。";
    case "CODEX_MARKET_HOME_DENIED":
      return "无法写入 Codex 数据目录，请检查当前账户对该目录的写入和删除权限。";
    case "CODEX_MARKET_CACHE_DENIED":
      return "无法访问 AIHub 插件缓存，请检查 AIHub 配置目录的读写权限。";
    case "CODEX_MARKET_TEMP_DENIED":
      return "系统临时目录和 AIHub 备用目录均不可用，请检查写入权限。";
    case "CODEX_MARKET_BUSY":
      return "插件文件正被占用。请稍后刷新列表，确认状态后再试。";
    case "CODEX_MARKET_DISK_FULL":
      return "磁盘空间不足，请释放空间后重试。";
    case "CODEX_MARKET_ACCESS_DENIED":
      return "Codex 执行插件操作时访问被拒绝。请检查插件和数据目录的访问权限，再刷新列表确认状态。";
  }
  const known = new Set([
    "Codex 返回数据过大",
    "插件市场目录不可用",
    "插件市场来源无法确认",
    "插件市场归属无法确认",
    "存在同名的其他插件市场，未修改其配置",
    "插件目录写入检查失败",
    "无法读取插件目录",
    "无法创建插件临时目录",
    "无法启动 Codex 插件管理器",
    "插件安装失败，恢复目录也失败",
    "插件市场已更新，但版本记录保存失败",
    "插件市场注册失败，恢复旧配置也失败",
    "插件市场注册失败，清理配置也失败",
    "发现同名其他插件市场，未修改其配置",
    "插件市场归属无法确认，未修改其配置",
    "当前 Codex 版本不支持此插件管理方式，请更新 Codex 后重试",
    "当前 Codex 使用自定义数据目录；此平台暂无法确认桌面版会使用该目录，请先使用默认目录",
    "找不到可用的 Codex 命令行，请先安装或更新 Codex",
    "所选 Codex 路径不可用，请在设置中重新选择程序",
    "所选 Codex 缺少插件管理组件，请重新解压完整安装包或更新 Codex",
    "插件目录已更新，请刷新后再安装",
    "插件操作超时，请检查网络后刷新状态",
    "插件内容校验失败，请刷新目录",
    "无法连接插件文件，请检查网络",
    "无法下载插件文件，请稍后重试",
    "插件文件大小校验失败",
    "插件目录大小校验失败",
    "插件包含不受支持的文件类型",
    "无法连接插件下载站",
    "插件下载站暂不可用",
    "插件包下载失败",
    "插件包下载中断",
    "插件下载长时间无响应，请检查网络后重试",
    "安装状态尚未确认，请刷新列表",
    "插件包校验失败",
    "插件内容校验失败",
    "请先开启社区插件市场",
    "插件目录已更新，请重新开启市场",
    "请重新开启社区插件市场以使用国内下载",
  ]);
  return known.has(code) ? code : fallback;
}

export interface CodexMarketPlugin {
  id: string;
  name: string;
  displayName: string;
  description: string;
  version: string;
  author: string;
  license: string;
  requiresAuth: boolean;
  installed: boolean | null;
  localOnly?: boolean;
  categories?: string[];
  skills: number;
  tags: string[];
}

export interface CodexPluginCatalog {
  revision: string;
  plugins: CodexMarketPlugin[];
  localError?: string;
}

interface CodexPluginChange {
  pluginId: string;
  restartRequired: boolean;
}

interface CodexPluginMarketChange {
  revision?: string;
  restartRequired: boolean;
}

export const codexPluginMarket = {
  list: () =>
    invoke<CodexPluginCatalog>("list_codex_market_plugins", {
      executablePath: getCodexDesktopPreferences().executablePath,
    }),
  enable: () =>
    invoke<CodexPluginMarketChange>("enable_codex_plugin_market", {
      executablePath: getCodexDesktopPreferences().executablePath,
    }),
  disable: () =>
    invoke<CodexPluginMarketChange>("disable_codex_plugin_market", {
      executablePath: getCodexDesktopPreferences().executablePath,
    }),
  install: (
    pluginId: string,
    revision: string,
    onProgress?: (progress: CodexMarketProgress) => void,
  ) => {
    const progress = new Channel<CodexMarketProgress>();
    if (onProgress)
      progress.onmessage = (event) =>
        onProgress({ ...event, channelId: progress.id });
    return invoke<CodexPluginChange>("install_codex_market_plugin", {
      pluginId,
      revision,
      progress,
      executablePath: getCodexDesktopPreferences().executablePath,
    });
  },
  cancel: (channelId: number) =>
    invoke<boolean>("cancel_codex_market_download", { channelId }),
  uninstall: (pluginId: string) =>
    invoke<CodexPluginChange>("uninstall_codex_market_plugin", {
      pluginId,
      executablePath: getCodexDesktopPreferences().executablePath,
    }),
};
