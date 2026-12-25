import { useEffect, useMemo, useSyncExternalStore } from "react";
import { isTauri } from "@tauri-apps/api/core";
import { useQuery } from "@tanstack/react-query";
import { settingsApi, type AppId } from "@/lib/api";
import type {
  ToolInstallationOverview,
  ToolInstallationReport,
  ToolVersion,
} from "@/lib/api/settings";
import { providersApi } from "@/lib/api/providers";
import { CLAUDE_DESKTOP_STATUS_QUERY_KEY } from "@/lib/query/queries";
import { orderAppIds } from "@/config/appConfig";
import { APP_IDS } from "@/config/appSpecs";
import { cliToolForApp, type ToolName } from "@/config/cliTools";
import { qoderEdition, qoderToolId, type QoderTool } from "@/config/qoder";
import { workbuddyEdition, type WorkBuddyEdition } from "@/config/workbuddy";
import { writeLocalCache } from "@/lib/localCache";
import type { Settings } from "@/types";
import {
  ensureInstallReportsLoaded,
  useToolInstallState,
} from "@/hooks/useToolInstallState";

/**
 * WorkBuddy、ZCode 没有命令可探。「接入」看配置文件在不在；「装没装」认应用本体或配置文件：
 * 装了没打开过时还没有配置文件，装在别处（或 Linux 上）时查不到应用本体。
 */
export async function getDesktopAppStatus(
  app: "workbuddy" | "zcode",
  edition?: WorkBuddyEdition,
) {
  const [config, detected, official] = await Promise.all([
    settingsApi.getConfigStatus(app, edition),
    settingsApi.isDesktopAppInstalled(app, edition),
    edition
      ? (settingsApi.getOfficialWorkbuddyInstallation?.(edition) ?? null)
      : null,
  ]);
  const appFound = detected || !!official;
  return {
    connected: config.exists,
    installed: config.exists || appFound,
    appFound,
    official,
  };
}

// 列表分组可以参考配置，下载入口和已安装标记只看当前版本的应用本体。
export function useWorkbuddyStatus(
  edition: WorkBuddyEdition,
  enabled: boolean,
) {
  return useQuery({
    queryKey: ["config-status", "workbuddy", edition],
    queryFn: () => getDesktopAppStatus("workbuddy", edition),
    staleTime: 30_000,
    enabled,
  });
}

const INSTALLED_APPS_CACHE_KEY = "installed-apps";
const INSTALLED_APPS_STORAGE_KEY = `cc-switch-cache:${INSTALLED_APPS_CACHE_KEY}`;
const installedAppsListeners = new Set<() => void>();
type InstalledApps = Partial<Record<AppId, boolean>>;
let lastRawInstalledCache: string | null | undefined = null;
let lastParsedInstalledCache: InstalledApps | undefined;

function normalizeInstalledApps(value: unknown): InstalledApps {
  const result: InstalledApps = {};
  if (!value || typeof value !== "object" || Array.isArray(value)) return result;
  for (const app of APP_IDS) {
    const flag = (value as Record<string, unknown>)[app];
    if (typeof flag === "boolean") result[app] = flag;
  }
  return result;
}

function readInstalledAppsStorage() {
  try {
    return localStorage.getItem(INSTALLED_APPS_STORAGE_KEY);
  } catch {
    return undefined;
  }
}

function getInstalledAppsCacheSnapshot(): InstalledApps | undefined {
  const raw = readInstalledAppsStorage();
  if (raw === undefined || raw === lastRawInstalledCache) {
    return lastParsedInstalledCache;
  }
  // After a write with blocked reads, the first readable value can still be
  // the pre-write cache. Keep the live result until storage actually changes.
  if (lastRawInstalledCache === undefined) {
    lastRawInstalledCache = raw;
    return lastParsedInstalledCache;
  }
  lastRawInstalledCache = raw;
  try {
    lastParsedInstalledCache = raw
      ? normalizeInstalledApps(JSON.parse(raw))
      : undefined;
  } catch {
    lastParsedInstalledCache = undefined;
  }
  return lastParsedInstalledCache;
}

function subscribeInstalledAppsCache(listener: () => void): () => void {
  installedAppsListeners.add(listener);
  return () => {
    installedAppsListeners.delete(listener);
  };
}

/** 本机有这个命令行应用：探到了版本、装了但跑不起来，或安装清单里有安装位置（和「卸载」出现的条件一致）。 */
export function isToolPresent(
  info:
    | {
        version?: string | null;
        installed_but_broken?: boolean;
        desktop_installation?: unknown;
        env_type?: ToolVersion["env_type"];
      }
    | undefined,
  report:
    | Pick<ToolInstallationOverview, "installs">
    | Pick<ToolInstallationReport, "installs">
    | undefined,
): boolean {
  if (info?.version || info?.installed_but_broken) return true;
  // The Windows report can list a native copy even when the distro has none.
  if (info?.env_type === "wsl") return false;
  return Boolean(
    info?.desktop_installation || (report?.installs?.length ?? 0) > 0,
  );
}

/** 缓存最近一次完整解析到的应用安装状态，供冷启动首屏对齐「应用」页顺序并通知已挂载订阅方。 */
export function writeInstalledAppsCache(installedByApp: InstalledApps): void {
  const normalized = normalizeInstalledApps(installedByApp);
  const serialized = JSON.stringify(normalized);
  const raw = readInstalledAppsStorage();
  if (raw !== serialized) {
    writeLocalCache(INSTALLED_APPS_CACHE_KEY, normalized);
  }
  // Track the actual persisted bytes separately from the in-memory snapshot.
  lastRawInstalledCache = raw === serialized ? raw : readInstalledAppsStorage();
  if (JSON.stringify(lastParsedInstalledCache) === serialized) return;
  lastParsedInstalledCache = normalized;
  installedAppsListeners.forEach((listener) => listener());
}

export function resolveCliInstalledStatus(
  tool: ToolName,
  ctx: {
    toolVersionByName: ReadonlyMap<string, ToolVersion>;
    overviews: Partial<Record<ToolName, ToolInstallationOverview>> | null;
    installReports: Partial<
      Record<ToolName, ToolInstallationReport | ToolInstallationOverview>
    > | null;
  },
): boolean | null {
  const info = ctx.toolVersionByName.get(tool);
  const overview = ctx.overviews?.[tool];
  const report = ctx.installReports?.[tool];
  const reportIsWsl = Boolean(report && "is_wsl" in report && report.is_wsl);
  if (info?.env_type === "wsl" || overview?.is_wsl || reportIsWsl) {
    // WSL stays unknown until its own version probe returns.
    return info ? isToolPresent(info, undefined) : null;
  }
  if (!info && !overview && !report) return null;
  return Boolean(
    overview?.desktop_installed ||
      overview?.installs.length ||
      isToolPresent(info, report),
  );
}

function resolveAppInstalledStatus(
  app: AppId,
  ctx: {
    toolVersionByName: ReadonlyMap<string, ToolVersion>;
    overviews: Partial<Record<ToolName, ToolInstallationOverview>> | null;
    installReports: Partial<
      Record<ToolName, ToolInstallationReport | ToolInstallationOverview>
    > | null;
    qoderTool: QoderTool;
    desktopInstalled: boolean | null;
    workbuddyInstalled: boolean | null;
    zcodeInstalled: boolean | null;
    agyDesktopInstalled: boolean | null;
    dshDesktopInstalled: boolean | null;
  },
): boolean | null {
  if (app === "claude-desktop") return ctx.desktopInstalled;
  if (app === "workbuddy") return ctx.workbuddyInstalled;
  if (app === "zcode") return ctx.zcodeInstalled;

  const tool = cliToolForApp(app, ctx.qoderTool);

  if (app === "qoder") {
    const otherQoderTool: ToolName =
      ctx.qoderTool === "qoder" ? "qodercn" : "qoder";
    if (resolveCliInstalledStatus(otherQoderTool, ctx) === true) {
      return true;
    }
  }

  const cliInstalled = resolveCliInstalledStatus(tool, ctx);

  if (tool === "agy") {
    if (cliInstalled === true) return true;
    if (ctx.agyDesktopInstalled === null || cliInstalled === null) return null;
    return ctx.agyDesktopInstalled;
  }
  if (tool === "dsh") {
    if (cliInstalled === true) return true;
    if (ctx.dshDesktopInstalled === null || cliInstalled === null) return null;
    return ctx.dshDesktopInstalled;
  }
  return cliInstalled;
}

export interface AppDisplayOrderResult {
  orderedApps: AppId[];
  installedApps: AppId[];
  notInstalledApps: AppId[];
  hasInstalledGrouping: boolean;
}

/**
 * 全应用统一排序：与「应用」页保持完全一致。
 * 先按 `settings.appOrder` 排基准顺序；在安装状态已解析（或有本地缓存）时，
 * 已安装应用排在前面、未安装应用排在后面，各自内部保持 `appOrder` 的相对次序。
 */
export function useAppDisplayOrder(
  settings?: Pick<
    Settings,
    "appOrder" | "qoderEdition" | "workbuddyEdition" | "language"
  > | null,
  language?: string,
  options?: { workbuddyStatusEnabled?: boolean },
): AppDisplayOrderResult {
  const inTauri = typeof isTauri === "function" && isTauri();
  const { installReports, overviews, toolVersionsCache } =
    useToolInstallState();

  useEffect(() => {
    if (inTauri) {
      void ensureInstallReportsLoaded();
    }
  }, [inTauri]);

  const { data: desktopStatus, isPending: isDesktopStatusPending } = useQuery({
    queryKey: CLAUDE_DESKTOP_STATUS_QUERY_KEY,
    queryFn: () =>
      typeof providersApi?.getClaudeDesktopStatus === "function"
        ? providersApi.getClaudeDesktopStatus()
        : Promise.resolve({
            supported: false,
            installed: false,
            configured: false,
          }),
    staleTime: 30_000,
    enabled: inTauri,
  });

  const wbEdition = workbuddyEdition(settings, language);
  const workbuddyAllowed = options?.workbuddyStatusEnabled ?? true;
  const workbuddyStatusEnabled = inTauri && workbuddyAllowed;

  const { data: workbuddyStatus, isPending: isWorkbuddyStatusPending } =
    useWorkbuddyStatus(wbEdition, workbuddyStatusEnabled);

  const { data: zcodeStatus, isPending: isZcodeStatusPending } = useQuery({
    queryKey: ["config-status", "zcode"],
    queryFn: () => getDesktopAppStatus("zcode"),
    staleTime: 30_000,
    enabled: inTauri,
  });

  const { data: officialClaude, isPending: isOfficialClaudePending } = useQuery(
    {
      queryKey: ["official-claude-desktop-installation"],
      queryFn: () =>
        typeof settingsApi?.getOfficialClaudeDesktopInstallation === "function"
          ? settingsApi.getOfficialClaudeDesktopInstallation()
          : Promise.resolve(null),
      staleTime: 30_000,
      enabled: inTauri,
    },
  );

  const { data: agyDesktopStatus, isPending: isAgyDesktopStatusPending } =
    useQuery({
      queryKey: ["agy-desktop-status"],
      queryFn: () =>
        typeof settingsApi?.getAgyDesktopStatus === "function"
          ? settingsApi.getAgyDesktopStatus()
          : Promise.resolve({
              supported: false,
              installed: false,
              version: null,
              installPath: null,
            }),
      staleTime: 30_000,
      enabled: inTauri,
    });

  const { data: dshDesktopStatus, isPending: isDshDesktopStatusPending } =
    useQuery({
      queryKey: ["dsh-desktop-status"],
      queryFn: () => settingsApi.getDshDesktopStatus(),
      staleTime: 30_000,
      enabled: inTauri,
    });

  const edition = qoderEdition(settings, language);
  const qoderTool = qoderToolId(edition);
  const appOrder = settings?.appOrder;

  const baseOrder = useMemo(() => orderAppIds(appOrder), [appOrder]);

  const toolVersionByName = useMemo(
    () =>
      new Map((toolVersionsCache?.data ?? []).map((tool) => [tool.name, tool])),
    [toolVersionsCache],
  );

  const desktopInstalled = officialClaude
    ? true
    : desktopStatus !== undefined && officialClaude !== undefined
      ? Boolean(desktopStatus.installed)
      : !inTauri || isDesktopStatusPending || isOfficialClaudePending
        ? null
        : false;
  const workbuddyInstalled = !workbuddyAllowed
    ? null
    : (workbuddyStatus?.installed ??
      (!inTauri || isWorkbuddyStatusPending ? null : false));
  const zcodeInstalled =
    zcodeStatus !== undefined
      ? Boolean(zcodeStatus.installed)
      : !inTauri || isZcodeStatusPending
        ? null
        : false;
  const agyDesktopInstalled =
    agyDesktopStatus !== undefined
      ? Boolean(agyDesktopStatus.installed)
      : !inTauri || isAgyDesktopStatusPending
        ? null
        : false;
  const dshDesktopInstalled =
    dshDesktopStatus !== undefined
      ? Boolean(dshDesktopStatus.installed)
      : !inTauri || isDshDesktopStatusPending
        ? null
        : false;

  const liveMap = useMemo(() => {
    const map: Partial<Record<AppId, boolean | null>> = {};
    for (const app of baseOrder) {
      map[app] = resolveAppInstalledStatus(app, {
        toolVersionByName,
        overviews,
        installReports,
        qoderTool,
        desktopInstalled,
        workbuddyInstalled,
        zcodeInstalled,
        agyDesktopInstalled,
        dshDesktopInstalled,
      });
    }
    return map;
  }, [
    agyDesktopInstalled,
    baseOrder,
    desktopInstalled,
    dshDesktopInstalled,
    installReports,
    overviews,
    qoderTool,
    toolVersionByName,
    workbuddyInstalled,
    zcodeInstalled,
  ]);

  useEffect(() => {
    const payload: InstalledApps = {};
    for (const app of baseOrder) {
      const installed = liveMap[app];
      if (installed == null) return;
      payload[app] = installed;
    }
    writeInstalledAppsCache(payload);
  }, [baseOrder, liveMap]);

  const cachedInstalled = useSyncExternalStore(
    subscribeInstalledAppsCache,
    getInstalledAppsCacheSnapshot,
  );
  const mergedCacheKey = baseOrder
    .map((app) => {
      const value = liveMap[app] ?? cachedInstalled?.[app] ?? null;
      return `${app}:${value === null ? "?" : value ? 1 : 0}`;
    })
    .join(",");

  return useMemo(() => {
    const merged: Partial<Record<AppId, boolean>> = {};
    let allResolved = true;
    for (const part of mergedCacheKey.split(",")) {
      const [app, flag] = part.split(":") as [AppId, string];
      if (flag === "?") {
        allResolved = false;
        break;
      }
      merged[app] = flag === "1";
    }

    if (!allResolved) {
      return {
        orderedApps: baseOrder,
        installedApps: baseOrder,
        notInstalledApps: [],
        hasInstalledGrouping: false,
      };
    }

    const installedApps = baseOrder.filter((app) => merged[app] === true);
    const notInstalledApps = baseOrder.filter((app) => merged[app] === false);
    return {
      orderedApps: [...installedApps, ...notInstalledApps],
      installedApps,
      notInstalledApps,
      hasInstalledGrouping: true,
    };
  }, [baseOrder, mergedCacheKey]);
}
