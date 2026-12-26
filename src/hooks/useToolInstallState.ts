import {
  useCallback,
  useEffect,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import { listen } from "@tauri-apps/api/event";
import { TOOL_NAMES, type ToolName } from "@/config/cliTools";
import { isOtherQoderEdition, type QoderTool } from "@/config/qoder";
import { settingsApi } from "@/lib/api";
import type {
  ToolInstallationOverview,
  ToolInstallationReport,
  ToolLifecycleAction,
  ToolUpdatePlan,
  ToolVersion,
  WslShellPreference,
} from "@/lib/api/settings";
import { isUpdateAvailable } from "@/lib/version";

export type ToolUpgradePreview = Pick<
  ToolInstallationReport,
  | "tool"
  | "installs"
  | "command"
  | "anchored"
  | "update_plan"
  | "confirmation_token"
> & { target_version?: string | null };

export type ToolUpdatePlans = Partial<Record<ToolName, ToolUpdatePlan[]>>;

interface PendingUpgrade {
  toolNames: ToolName[];
  plans: ToolUpgradePreview[];
  updatePlans?: ToolUpdatePlans;
  fromBatchEntry: boolean;
  wslShellByTool: Record<string, WslShellPreference>;
}

// 工具版本探测代价高：每个工具一次 `--version` 子进程 + 一次 npm/github/pypi 网络请求。
// 「应用」页离开就卸载，每次回来都重挂，若都全量重查纯属浪费。用「模块级」缓存（生命周期 = JS 模块 = 应用会话，不随组件卸载销毁）
// 成功结果保留 10 分钟；没拿到本地版本的结果单独计时，30 秒后可在重挂/聚焦时重查。
// at 仍是最近一次全量加载完成时刻，单工具恢复不能延长其它工具的成功缓存。
const TOOL_VERSIONS_CACHE_TTL_MS = 10 * 60 * 1000; // 10 分钟
const FAILED_TOOL_PROBE_TTL_MS = 30_000;
const TOOL_PROBE_RETRY_DELAY_MS = 2_000;
let toolVersionRequestSequence = 0;
// 全量安装清单扫描的在途请求：快速重挂与启动后台检查共用一次，强制重查另起一次。
// 单工具重扫由 appliedToolInstallationRequests 按工具排序，迟到的旧报告不能覆盖新报告。
let inflightInstallations: Promise<void> | null = null;
// The sidebar loads only paths. Apps also needs the full per-copy reports.
let installationOverviewsLoaded = false;
let installationDetailsLoaded = false;
let inflightInstallationDetails: Promise<void> | null = null;
const latestToolVersionRequests = new Map<string, number>();
let toolInstallationRequestSequence = 0;
const appliedToolInstallationRequests = new Map<string, number>();
const appliedToolOverviewRequests = new Map<string, number>();

/**
 * 安装 / 升级 / 卸载的进度（后端 `tool-lifecycle-progress` 事件）。所有写入在后端
 * 串行执行，前面有别的工具在跑时先是 queued；轮到它后 running，并带命令最新一行输出。
 */
type ToolProgress =
  | { stage: "queued" }
  | { stage: "running"; startedAt: number; line?: string };

interface ToolLifecycleProgressEvent {
  tools: string[];
  stage: "queued" | "running" | "output";
  line?: string;
}

interface ToolManagementState {
  toolVersionsCache: { data: ToolVersion[]; at: number } | null;
  failedToolProbes: ReadonlyMap<string, { at: number; retried: boolean }>;
  pendingToolVersionRequests: ReadonlyMap<string, number>;
  busyTools: ReadonlyMap<ToolName, ToolLifecycleAction>;
  toolProgress: ReadonlyMap<ToolName, ToolProgress>;
  pendingUpgrades: readonly PendingUpgrade[];
  batchAction: ToolLifecycleAction | null;
  /** 每个工具的安装分布（路径、来源、多处安装），页面打开时探测一次 */
  installReports: Partial<Record<ToolName, ToolInstallationReport>> | null;
  installationReportsPending: boolean;
  overviews: Partial<Record<ToolName, ToolInstallationOverview>> | null;
}

// 安装/升级不会随设置页卸载而结束。将任务、确认队列与版本结果一起保留在会话中，
// 让新挂载的页面立即恢复进度，并收到原任务的完成结果。
let toolManagementState: ToolManagementState = {
  toolVersionsCache: null,
  failedToolProbes: new Map(),
  pendingToolVersionRequests: new Map(),
  busyTools: new Map(),
  toolProgress: new Map(),
  pendingUpgrades: [],
  batchAction: null,
  installReports: null,
  installationReportsPending: false,
  overviews: null,
};
const toolManagementListeners = new Set<() => void>();
const getToolManagementState = (): Readonly<ToolManagementState> =>
  toolManagementState;
function subscribeToolManagement(listener: () => void) {
  toolManagementListeners.add(listener);
  return () => {
    toolManagementListeners.delete(listener);
  };
}
function updateToolManagementState(update: Partial<ToolManagementState>) {
  toolManagementState = { ...toolManagementState, ...update };
  toolManagementListeners.forEach((listener) => listener());
}

// 预检、等待确认、执行与版本刷新共用同一把工具锁。切页后回调也必须读取最新状态。
export const toolLifecycle = {
  reserve(requested: ToolName[], action: ToolLifecycleAction) {
    const { busyTools } = toolManagementState;
    const tools = requested.filter((name) => !busyTools.has(name));
    if (tools.length) {
      const next = new Map(busyTools);
      for (const name of tools) next.set(name, action);
      updateToolManagementState({ busyTools: next });
    }
    return tools;
  },

  release(tools: ToolName[]) {
    if (tools.length === 0) return;
    const busyTools = new Map(toolManagementState.busyTools);
    const toolProgress = new Map(toolManagementState.toolProgress);
    for (const name of tools) {
      busyTools.delete(name);
      toolProgress.delete(name);
    }
    updateToolManagementState({ busyTools, toolProgress });
  },

  setBatchAction(batchAction: ToolLifecycleAction | null) {
    updateToolManagementState({ batchAction });
  },

  // 指定安装路径的升级没有经过预检，需要在入队时同时加锁。
  queueUpgrade(upgrade: PendingUpgrade, lock: "held" | "acquire") {
    const pendingUpgrades = [...toolManagementState.pendingUpgrades, upgrade];
    if (lock === "held") {
      updateToolManagementState({ pendingUpgrades });
      return;
    }
    const busyTools = new Map(toolManagementState.busyTools);
    for (const tool of upgrade.toolNames) {
      if (busyTools.has(tool)) return;
      busyTools.set(tool, "update");
    }
    updateToolManagementState({ busyTools, pendingUpgrades });
  },

  takeUpgrade(expected: PendingUpgrade | null): expected is PendingUpgrade {
    const { pendingUpgrades } = toolManagementState;
    if (!expected || pendingUpgrades[0] !== expected) return false;
    updateToolManagementState({ pendingUpgrades: pendingUpgrades.slice(1) });
    return true;
  },
};

function beginToolVersionRequests(names: string[]): number {
  const requestId = ++toolVersionRequestSequence;
  const pending = new Map(toolManagementState.pendingToolVersionRequests);
  for (const name of names) {
    latestToolVersionRequests.set(name, requestId);
    pending.set(name, requestId);
  }
  updateToolManagementState({ pendingToolVersionRequests: pending });
  return requestId;
}

function finishToolVersionRequests(names: string[], requestId: number) {
  const pending = new Map(toolManagementState.pendingToolVersionRequests);
  let changed = false;
  for (const name of names) {
    if (pending.get(name) === requestId) {
      pending.delete(name);
      changed = true;
    }
  }
  // 后台请求没有页面局部 loading 更新，必须通知重试逻辑重新检查资格。
  if (changed)
    updateToolManagementState({ pendingToolVersionRequests: pending });
}

// 进度只记给仍在忙的工具：任务结束后迟到的输出不会让卡片重新出现进度。
function applyToolProgressEvent(event: ToolLifecycleProgressEvent) {
  const next = new Map(toolManagementState.toolProgress);
  let changed = false;
  for (const name of event.tools) {
    const tool = name as ToolName;
    if (!toolManagementState.busyTools.has(tool)) continue;
    const current = next.get(tool);
    if (event.stage === "queued") {
      next.set(tool, { stage: "queued" });
    } else if (event.stage === "running" || current?.stage !== "running") {
      next.set(tool, {
        stage: "running",
        startedAt: Date.now(),
        line: event.line,
      });
    } else if (event.line) {
      next.set(tool, { ...current, line: event.line });
    } else {
      continue;
    }
    changed = true;
  }
  if (changed) updateToolManagementState({ toolProgress: next });
}

// 与任务一样跟随应用会话：离开「应用」页时任务还在跑，监听也不能停。
let toolProgressListener: Promise<unknown> | null = null;
function ensureToolProgressListener() {
  toolProgressListener ??= listen<ToolLifecycleProgressEvent>(
    "tool-lifecycle-progress",
    ({ payload }) => applyToolProgressEvent(payload),
  ).catch((error) => {
    toolProgressListener = null;
    console.error("[useToolManagement] Failed to listen for progress", error);
  });
}

// 把探测结果按 name 合并进已有列表：替换同名项、追加新项；空列表时直接采用新结果。
// 组件 state 与模块缓存共用同一套合并语义（单工具与全量探测都经此函数）。
function mergeToolVersions(
  prev: ToolVersion[],
  updated: ToolVersion[],
): ToolVersion[] {
  if (prev.length === 0) return updated;
  const byName = new Map(updated.map((t) => [t.name, t]));
  const merged = prev.map((t) => byName.get(t.name) ?? t);
  const existing = new Set(prev.map((t) => t.name));
  for (const u of updated) {
    if (!existing.has(u.name)) merged.push(u);
  }
  return merged;
}

function staleToolNames(force = false): ToolName[] {
  const {
    toolVersionsCache: cache,
    failedToolProbes,
    busyTools,
    pendingToolVersionRequests,
  } = toolManagementState;
  const now = Date.now();
  return TOOL_NAMES.filter((name) => {
    if (busyTools.has(name)) return false;
    if (!force && pendingToolVersionRequests.has(name)) return false;
    if (force || !cache || !cache.data.some((tool) => tool.name === name)) {
      return true;
    }
    const failure = failedToolProbes.get(name);
    if (failure) return now - failure.at >= FAILED_TOOL_PROBE_TTL_MS;
    // Completed cards in the first scan still have at=0 until the last reply.
    if (!cache.at && inflightToolVersionsLoad) return false;
    return now - cache.at >= TOOL_VERSIONS_CACHE_TTL_MS;
  });
}

function normalizeOverviewReport(
  overview: ToolInstallationOverview | ToolInstallationReport,
): ToolInstallationReport {
  if ("is_conflict" in overview) {
    return overview;
  }
  return {
    tool: overview.tool,
    installs: overview.installs.map((install) => ({
      ...install,
      version: null,
      runnable: true,
      error: null,
    })),
    is_conflict: false,
    needs_confirmation: false,
    command: "",
    anchored: false,
    unmanaged: false,
  };
}

function commitToolOverviews(
  reports: ToolInstallationOverview[],
  requestId: number,
) {
  const nextOverviews = { ...toolManagementState.overviews };
  let overviewChanged = false;
  for (const report of reports) {
    if (requestId > (appliedToolOverviewRequests.get(report.tool) ?? 0)) {
      appliedToolOverviewRequests.set(report.tool, requestId);
      nextOverviews[report.tool as ToolName] = report;
      overviewChanged = true;
    }
  }
  if (overviewChanged) {
    updateToolManagementState({ overviews: nextOverviews });
  }
}

function commitInstallReports(
  reports: Array<ToolInstallationOverview | ToolInstallationReport>,
  requestId: number,
  seedOnly = false,
) {
  const next = { ...toolManagementState.installReports };
  let changed = false;
  for (const report of reports) {
    // An overview retry may fill missing rows without displacing details.
    if (seedOnly && next[report.tool as ToolName]) continue;
    // 独立排序且仅在提交时登记，避免迟到扫描覆盖新报告或失败请求阻断有效旧报告。
    if (requestId > (appliedToolInstallationRequests.get(report.tool) ?? 0)) {
      if (!seedOnly) appliedToolInstallationRequests.set(report.tool, requestId);
      next[report.tool as ToolName] = normalizeOverviewReport(report);
      changed = true;
    }
  }
  if (changed) updateToolManagementState({ installReports: next });
}

export function currentToolReport(tool: ToolName) {
  return toolManagementState.installReports?.[tool];
}

export function hasDesktopInstallation(tool: string): boolean {
  return (
    toolManagementState.toolVersionsCache?.data.some(
      (version) => version.name === tool && version.desktop_installation,
    ) ?? false
  );
}

/** 诊断发出时就排好顺序。只有成功返回的报告才能覆盖更早的扫描。 */
export function beginInstallationScan() {
  const requestId = ++toolInstallationRequestSequence;
  return (reports: ToolInstallationReport[]) =>
    commitInstallReports(reports, requestId);
}

/** 安装变更会改变默认路径，两个清单都要拒绝之前发出的迟到响应。 */
export function invalidateToolInstallation(toolName: ToolName) {
  const seq = ++toolInstallationRequestSequence;
  appliedToolInstallationRequests.set(toolName, seq);
  appliedToolOverviewRequests.set(toolName, seq);
  const nextReports = { ...toolManagementState.installReports };
  const nextOverviews = { ...toolManagementState.overviews };
  delete nextReports[toolName];
  delete nextOverviews[toolName];
  updateToolManagementState({
    installReports: nextReports,
    overviews: nextOverviews,
  });
}

export async function refreshToolInstallations(names: string[]) {
  if (
    names.length === 0 ||
    typeof settingsApi.listToolInstallations !== "function"
  ) {
    return;
  }
  const requestId = ++toolInstallationRequestSequence;
  try {
    const reports = await settingsApi.listToolInstallations([
      ...new Set(names),
    ]);
    commitToolOverviews(reports, requestId);
    commitInstallReports(reports, requestId);
  } catch (error) {
    console.error("[useToolManagement] Installation check failed", error);
  }
}

function commitToolVersionResults(
  results: ToolVersion[],
  requestId: number,
): { committed: ToolVersion[]; installationsToRefresh: string[] } {
  const current = results.filter(
    (tool) => latestToolVersionRequests.get(tool.name) === requestId,
  );
  if (current.length === 0)
    return { committed: [], installationsToRefresh: [] };
  const {
    toolVersionsCache: cache,
    failedToolProbes,
    installReports,
    overviews,
  } = toolManagementState;
  const failures = new Map(failedToolProbes);
  const installationsToRefresh: string[] = [];
  for (const tool of current) {
    const previous = failures.get(tool.name);
    if (tool.version || tool.desktop_installation) {
      // 上一轮失败过、这次恢复了：安装信息可能也变了，顺手重扫。
      if (previous) installationsToRefresh.push(tool.name);
      failures.delete(tool.name);
    } else {
      // 版本消失时重验缓存路径，外部卸载后不能一直用旧路径挡住安装入口。
      if (
        installReports?.[tool.name as ToolName]?.installs.length ||
        overviews?.[tool.name as ToolName]?.installs.length
      ) {
        installationsToRefresh.push(tool.name);
      }
      failures.set(tool.name, {
        at: Date.now(),
        retried: previous?.retried ?? false,
      });
    }
  }
  // 只有全量加载完成才能更新时间戳。首次探测中的部分结果以 at=0 标记，
  // 单工具刷新也要沿用上次全量加载的时间。
  updateToolManagementState({
    toolVersionsCache: {
      data: mergeToolVersions(cache?.data ?? [], current),
      at: cache?.at ?? 0,
    },
    failedToolProbes: failures,
  });
  return { committed: current, installationsToRefresh };
}

// 安装分布：路径、来源（npm / 原生 / Homebrew…）、有没有多处安装。只在本机定位，不跑命令、
// 不联网。快速重挂、启动时的后台检查和页面共用在途请求；「检查更新」强制重查。
function loadInstallationOverviews(options?: {
  force?: boolean;
}): Promise<void> {
  if (!options?.force && installationOverviewsLoaded) return Promise.resolve();
  if (!options?.force && inflightInstallations) return inflightInstallations;
  const seedOnly =
    !options?.force &&
    (installationDetailsLoaded || inflightInstallationDetails !== null);
  const requestId = ++toolInstallationRequestSequence;
  let load!: Promise<void>;
  load = (async () => {
    try {
      const reports = await settingsApi.listToolInstallations([...TOOL_NAMES]);
      commitToolOverviews(reports, requestId);
      commitInstallReports(reports, requestId, seedOnly);
      installationOverviewsLoaded = true;
    } catch (error) {
      console.error("[useToolManagement] listToolInstallations failed", error);
    } finally {
      if (inflightInstallations === load) {
        inflightInstallations = null;
      }
    }
  })();
  inflightInstallations = load;
  return load;
}

/**
 * OpenCode 命令行实际用的那处是 OpenCode Desktop 自带的：它随 Desktop 应用更新，
 * AIHub Switch 不给它升级（npm 升级只会另装一份），也不算进「全部更新」和侧栏圆点。
 */
export function isDesktopManagedTool(
  toolName: string,
  reports: Partial<Record<ToolName, ToolInstallationOverview>> | null,
): boolean {
  // 安装概览只枚举本机路径，WSL 里独立安装的那份不归桌面版管
  if (toolName !== "opencode" || reports?.opencode?.is_wsl) return false;
  const installs = reports?.opencode?.installs ?? [];
  const defaultInstall =
    installs.find((install) => install.is_path_default) ?? installs[0];
  return defaultInstall?.source === "desktop";
}

// 进行中的后台检查或全量探测：同时或快速重挂打开「应用」页直接复用，不再重复起全量探测。
let backgroundToolCheck: Promise<void> | null = null;
let inflightToolVersionsLoad: Promise<void> | null = null;
/**
 * 设置里打开了「启动时检查应用更新」时，启动后在后台查一次（结果进同一个模块缓存）。
 * 不弹任何提示，只让侧栏「应用」上出现圆点。
 */
export function checkToolUpdatesInBackground(): Promise<void> {
  backgroundToolCheck ??= runBackgroundToolCheck().finally(() => {
    backgroundToolCheck = null;
  });
  return backgroundToolCheck;
}

async function runBackgroundToolCheck(): Promise<void> {
  // The Apps page can start before the startup preference arrives. Let its
  // scan publish the cache timestamp before deciding which tools are stale.
  if (inflightToolVersionsLoad) await inflightToolVersionsLoad;
  const cache = toolManagementState.toolVersionsCache;
  const refreshCacheTime =
    !cache || Date.now() - cache.at >= TOOL_VERSIONS_CACHE_TTL_MS;
  const names = staleToolNames();
  if (names.length === 0) return;
  const requestId = beginToolVersionRequests(names);
  let anyCommitted = false;
  try {
    // 与 loadAllToolVersions 一致按工具并发探测：先完成的卡片立即写入缓存并呈现，
    // 不因单个远端源超时（如 Cloud Run / GitHub+PyPI）阻塞其余工具与侧栏更新红点。
    await Promise.all(
      names.map(async (toolName) => {
        try {
          const updated = await settingsApi.getToolVersions([toolName]);
          const { committed, installationsToRefresh } =
            commitToolVersionResults(updated, requestId);
          if (committed.length === 0) return;
          anyCommitted = true;
          // OpenCode 有新版时先弄清它是不是 Desktop 自带的，免得侧栏为一个这里升不了的
          // 版本亮圆点。只定位、不跑命令，结果页面打开时直接复用。
          if (
            committed.some(
              (tool) =>
                tool.name === "opencode" &&
                isUpdateAvailable(tool.version, tool.latest_version),
            )
          ) {
            installationsToRefresh.push("opencode");
          }
          await refreshToolInstallations(installationsToRefresh);
        } catch (error) {
          console.error(
            `[useToolManagement] Background update check failed for ${toolName}`,
            error,
          );
        }
      }),
    );
  } finally {
    finishToolVersionRequests(names, requestId);
  }
  // 只有这次后台检查覆盖了整个过期缓存时才重置 TTL：失败项恢复不延长其它工具的缓存。
  if (anyCommitted && refreshCacheTime) {
    const latest = toolManagementState.toolVersionsCache;
    if (latest) {
      updateToolManagementState({
        toolVersionsCache: { ...latest, at: Date.now() },
      });
    }
  }
}

function useToolSnapshot() {
  return useSyncExternalStore(subscribeToolManagement, getToolManagementState);
}

/** 只读安装分布和版本结果。不会注册任务监听或触发版本探测。 */
export function useToolInstallState() {
  const { installReports, overviews, toolVersionsCache } = useToolSnapshot();
  return { installReports, overviews, toolVersionsCache };
}

/** 首次进入应用页才启动进度监听，离开后继续接收在途任务的进度。 */
export function useToolManagementState() {
  const state = useToolSnapshot();
  useEffect(ensureToolProgressListener, []);
  return state;
}

/** 仅在本机定位 CLI 安装分布（不跑命令、不联网），供侧栏与应用配置页复用。 */
export function ensureInstallReportsLoaded(): Promise<void> {
  if (typeof settingsApi.listToolInstallations !== "function") {
    return Promise.resolve();
  }
  return loadInstallationOverviews();
}

/** 已检查过的命令行应用里有没有可升级的（不触发检查，只读缓存）。 */
export function useToolUpdatesAvailable(
  qoderTool: QoderTool = "qoder",
): boolean {
  const { toolVersionsCache, installReports, overviews } = useToolInstallState();
  return (
    toolVersionsCache?.data.some(
      (tool) =>
        !isOtherQoderEdition(tool.name, qoderTool) &&
        !isDesktopManagedTool(tool.name, overviews) &&
        !tool.desktop_managed &&
        !installReports?.[tool.name as ToolName]?.unmanaged &&
        isUpdateAvailable(tool.version, tool.latest_version),
    ) ?? false
  );
}

/** 仅「应用」页挂载时探测版本和重试。侧栏及排序只订阅共享快照。 */
export function useToolVersionProbes({
  toolVersionsCache,
  failedToolProbes,
  pendingToolVersionRequests,
  busyTools,
}: Readonly<ToolManagementState>) {
  // 有缓存（哪怕已超期）就先展示旧值、初始不 loading；超期时由挂载副作用触发后台
  // 重查（stale-while-revalidate）。无缓存（首次）才从 loading 起步。
  const [isLoadingTools, setIsLoadingTools] = useState(
    () => toolVersionsCache === null,
  );
  const pendingVersionLoads = useRef(0);

  const [wslShellByTool, setWslShellByTool] = useState<
    Record<string, WslShellPreference>
  >({});
  const [loadingTools, setLoadingTools] = useState<Record<string, boolean>>({});

  const refreshToolVersions = useCallback(
    async (
      toolNames: ToolName[],
      wslOverrides?: Record<string, WslShellPreference>,
      options?: { refreshInstallations?: boolean },
    ): Promise<ToolVersion[]> => {
      if (toolNames.length === 0) return [];

      // 请求顺序跨组件挂载保留，旧页面的迟到响应不能覆盖后续刷新或升级结果。
      const requestId = beginToolVersionRequests(toolNames);

      // 单工具刷新使用统一后端入口（get_tool_versions）并带工具过滤。
      setLoadingTools((prev) => {
        const next = { ...prev };
        for (const name of toolNames) next[name] = true;
        return next;
      });

      try {
        const updated = await settingsApi.getToolVersions(
          toolNames,
          wslOverrides,
        );
        const { committed, installationsToRefresh } = commitToolVersionResults(
          updated,
          requestId,
        );
        if (committed.length === 0) return [];
        // 手动重试也校验尚未返回的初始报告，避免它迟到后写回过期路径。
        if (options?.refreshInstallations) {
          for (const tool of committed) installationsToRefresh.push(tool.name);
        }
        await refreshToolInstallations(installationsToRefresh);
        // 返回刷新结果，调用方可据此判断版本是否真的探到（避免读 state 撞 stale closure）。
        return committed;
      } catch (error) {
        console.error("[useToolManagement] Failed to refresh tools", error);
        return [];
      } finally {
        finishToolVersionRequests(toolNames, requestId);
        setLoadingTools((prev) => {
          const next = { ...prev };
          for (const name of toolNames) {
            if (latestToolVersionRequests.get(name) === requestId) {
              next[name] = false;
            }
          }
          return next;
        });
      }
    },
    [],
  );

  const loadAllToolVersions = useCallback(
    async (options?: { force?: boolean }) => {
      const force = options?.force ?? false;
      const runTracked = async (work: () => Promise<void>) => {
        pendingVersionLoads.current += 1;
        setIsLoadingTools(true);
        try {
          await work();
        } finally {
          pendingVersionLoads.current -= 1;
          setIsLoadingTools(pendingVersionLoads.current > 0);
        }
      };

      // Only the initial scan (at = 0 until complete) should keep a remount
      // loading. A later refresh can finish against the shared cache.
      const needsInitialScan =
        !force && !toolManagementState.toolVersionsCache?.at;
      if (needsInitialScan && backgroundToolCheck) {
        await runTracked(() => backgroundToolCheck!);
      }

      const cache = toolManagementState.toolVersionsCache;
      const refreshCacheTime =
        force || !cache || Date.now() - cache.at >= TOOL_VERSIONS_CACHE_TTL_MS;
      const names = staleToolNames(force);
      if (names.length === 0) {
        if (needsInitialScan && inflightToolVersionsLoad) {
          await runTracked(() => inflightToolVersionsLoad!);
        } else if (pendingVersionLoads.current === 0) {
          setIsLoadingTools(false);
        }
        return;
      }

      await runTracked(async () => {
        let load!: Promise<void>;
        load = (async () => {
          try {
            await Promise.all(
              names.map((toolName) =>
                refreshToolVersions([toolName], wslShellByTool),
              ),
            );
          } finally {
            const latestCache = toolManagementState.toolVersionsCache;
            if (latestCache && refreshCacheTime) {
              updateToolManagementState({
                toolVersionsCache: { ...latestCache, at: Date.now() },
              });
            }
          }
        })();
        inflightToolVersionsLoad ??= load;
        try {
          await load;
        } finally {
          if (inflightToolVersionsLoad === load) {
            inflightToolVersionsLoad = null;
          }
        }
      });
    },
    [wslShellByTool, refreshToolVersions],
  );

  const handleToolShellChange = async (toolName: ToolName, value: string) => {
    const wslShell = value === "auto" ? null : value;
    const nextPref: WslShellPreference = {
      ...(wslShellByTool[toolName] ?? {}),
      wslShell,
    };
    setWslShellByTool((prev) => ({ ...prev, [toolName]: nextPref }));
    await refreshToolVersions([toolName], { [toolName]: nextPref });
  };

  const handleToolShellFlagChange = async (
    toolName: ToolName,
    value: string,
  ) => {
    const wslShellFlag = value === "auto" ? null : value;
    const nextPref: WslShellPreference = {
      ...(wslShellByTool[toolName] ?? {}),
      wslShellFlag,
    };
    setWslShellByTool((prev) => ({ ...prev, [toolName]: nextPref }));
    await refreshToolVersions([toolName], { [toolName]: nextPref });
  };

  const loadInstallations = useCallback(
    async (options?: { force?: boolean }) => {
      const overview = loadInstallationOverviews(options);
      if (
        typeof settingsApi.getToolInstallationReports === "function" &&
        (options?.force ||
          (!installationDetailsLoaded && !inflightInstallationDetails))
      ) {
        const commit = beginInstallationScan();
        installationDetailsLoaded = false;
        updateToolManagementState({ installationReportsPending: true });
        let details!: Promise<void>;
        details = settingsApi
          .getToolInstallationReports([...TOOL_NAMES])
          .then((reports) => {
            commit(reports);
            if (inflightInstallationDetails === details) {
              installationDetailsLoaded = true;
            }
          })
          .catch((error) =>
            console.error(
              "[useToolManagement] getToolInstallationReports failed",
              error,
            ),
          )
          .finally(() => {
            if (inflightInstallationDetails === details) {
              inflightInstallationDetails = null;
              updateToolManagementState({ installationReportsPending: false });
            }
          });
        inflightInstallationDetails = details;
      }
      await Promise.all([overview, inflightInstallationDetails]);
    },
    [],
  );

  useEffect(() => {
    void loadAllToolVersions();
    void loadInstallations();
    // Mount-only: loadAllToolVersions is intentionally excluded to avoid
    // re-fetching all tools whenever wslShellByTool changes. Single-tool
    // refreshes are handled by refreshToolVersions in the shell/flag handlers.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    const recheck = () => {
      if (!document.hidden) void loadAllToolVersions();
    };
    window.addEventListener("focus", recheck);
    document.addEventListener("visibilitychange", recheck);
    return () => {
      window.removeEventListener("focus", recheck);
      document.removeEventListener("visibilitychange", recheck);
    };
  }, [loadAllToolVersions]);

  useEffect(() => {
    // 每次失败只做一次短延迟重试，避免对真正未安装的工具持续轮询。
    const names = TOOL_NAMES.filter((name) => {
      const failure = failedToolProbes.get(name);
      return (
        failure &&
        !failure.retried &&
        !busyTools.has(name) &&
        !pendingToolVersionRequests.has(name)
      );
    });
    if (names.length === 0) return;
    const due = Math.min(
      ...names.map(
        (name) => failedToolProbes.get(name)!.at + TOOL_PROBE_RETRY_DELAY_MS,
      ),
    );
    let timer: number | undefined;
    const scheduleRetry = () => {
      window.clearTimeout(timer);
      if (document.hidden) return;
      timer = window.setTimeout(
        () => {
          if (document.hidden) return;
          const failures = new Map(toolManagementState.failedToolProbes);
          const retry = names.filter((name) => {
            const failure = failures.get(name);
            if (
              !failure ||
              failure.retried ||
              toolManagementState.pendingToolVersionRequests.has(name) ||
              toolManagementState.busyTools.has(name) ||
              Date.now() - failure.at < TOOL_PROBE_RETRY_DELAY_MS
            ) {
              return false;
            }
            failures.set(name, { ...failure, retried: true });
            return true;
          });
          if (retry.length === 0) return;
          updateToolManagementState({ failedToolProbes: failures });
          void Promise.all(
            retry.map((name) => refreshToolVersions([name], wslShellByTool)),
          );
        },
        Math.max(0, due - Date.now()),
      );
    };
    scheduleRetry();
    document.addEventListener("visibilitychange", scheduleRetry);
    return () => {
      window.clearTimeout(timer);
      document.removeEventListener("visibilitychange", scheduleRetry);
    };
  }, [
    failedToolProbes,
    pendingToolVersionRequests,
    busyTools,
    refreshToolVersions,
    wslShellByTool,
  ]);

  const checkForUpdates = useCallback(async () => {
    await Promise.all([
      loadAllToolVersions({ force: true }),
      loadInstallations({ force: true }),
    ]);
  }, [loadAllToolVersions, loadInstallations]);

  return {
    isLoadingTools,
    loadingTools,
    wslShellByTool,
    checkForUpdates,
    refreshToolVersions,
    handleToolShellChange,
    handleToolShellFlagChange,
  };
}
