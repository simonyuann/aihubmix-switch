import { useCallback, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { useQueries, useQuery } from "@tanstack/react-query";
import {
  beginInstallationScan,
  currentToolReport,
  hasDesktopInstallation,
  invalidateToolInstallation,
  isDesktopManagedTool,
  refreshToolInstallations,
  toolLifecycle,
  useToolManagementState,
  useToolVersionProbes,
  type ToolUpdatePlans,
  type ToolUpgradePreview,
} from "@/hooks/useToolInstallState";
import { getToolInstallSourceLabel } from "@/components/settings/ToolInstallRow";
import { toast } from "@/lib/toast";
import { settingsApi } from "@/lib/api";
import type {
  InstallMethod,
  ToolInstallation,
  ToolInstallationReport,
  ToolInstallationUpdate,
  ToolLifecycleAction,
  ToolUninstallPlan,
  ToolUpdatePlan,
  ToolVersion,
  WslShellPreference,
} from "@/lib/api/settings";
import { TOOL_NAMES, toolDisplayName, type ToolName } from "@/config/cliTools";
import { isOtherQoderEdition, type QoderTool } from "@/config/qoder";
import {
  extractErrorMessage,
  translateToolUninstallError,
} from "@/utils/errorUtils";
import { isWindows } from "@/lib/platform";
import { isUpdateAvailable, isPrereleaseVersion } from "@/lib/version";

// Desktop Codex is listed separately from its independent CLI installations.
export function useDesktopCliInstallations(
  tool: string,
  lastCheckedAt: number | null,
  enabled: boolean,
) {
  return useQuery({
    queryKey: ["desktop-cli-installations", tool, lastCheckedAt],
    queryFn: async () =>
      (await settingsApi.probeToolInstallations([tool]))[0] ?? null,
    enabled,
    staleTime: 30_000,
    retry: false,
  });
}

export function hermesUninstallMayLeaveFiles(plan: ToolUninstallPlan) {
  return isWindows() && plan.tool === "hermes" && !plan.wsl_distro;
}

/**
 * npm 全局安装在链接可执行文件时撞到不归它管的同名文件会以 EEXIST 退出（#9173），
 * 原样输出的结尾却是 npm 建议的 `--force`，照做会覆盖用户另一种安装方式的启动脚本。
 * 认出这类失败并取出冲突路径，交给调用方换成可操作的提示。
 */
export function npmBinCollisionPath(detail: string): string | null {
  if (!detail.includes("EEXIST")) return null;
  const match = detail.match(/File exists:\s*(.+?)\s*$/m);
  return match?.[1] ?? null;
}

export function availableInstallationUpdate(
  entry: ToolInstallationUpdate | undefined,
) {
  if (
    !entry?.installation.runnable ||
    entry.update_blocked_by_node ||
    entry.installation.source === "desktop" ||
    entry.installation.source === "official"
  ) {
    return undefined;
  }
  return isUpdateAvailable(entry.installation.version, entry.latest_version)
    ? (entry.plan ?? undefined)
    : undefined;
}

function previewInstallationUpdate(
  tool: ToolName,
  installs: ToolInstallation[],
  plan: ToolUpdatePlan,
  targetVersion?: string | null,
): ToolUpgradePreview {
  return {
    tool,
    installs,
    command: plan.command,
    anchored: true,
    update_plan: plan,
    target_version: targetVersion,
  };
}

export const WSL_SHELL_OPTIONS = ["sh", "bash", "zsh", "fish", "dash"] as const;
// UI-friendly order: login shell first.
export const WSL_SHELL_FLAG_OPTIONS = ["-lic", "-lc", "-c"] as const;

export const ENV_BADGE_CONFIG: Record<
  string,
  { labelKey: string; className: string }
> = {
  wsl: {
    labelKey: "settings.envBadge.wsl",
    className:
      "bg-orange-500/10 text-orange-600 dark:text-orange-400 border-orange-500/20",
  },
  windows: {
    labelKey: "settings.envBadge.windows",
    className:
      "bg-blue-500/10 text-blue-600 dark:text-blue-400 border-blue-500/20",
  },
  macos: {
    labelKey: "settings.envBadge.macos",
    className:
      "bg-gray-500/10 text-gray-600 dark:text-gray-400 border-gray-500/20",
  },
  linux: {
    labelKey: "settings.envBadge.linux",
    className:
      "bg-green-500/10 text-green-600 dark:text-green-400 border-green-500/20",
  },
};

const EMPTY_TOOL_VERSIONS: ToolVersion[] = [];

const isNodePackageManagerSource = (source?: string | null) =>
  Boolean(source && ["npm", "pnpm", "bun", "yarn", "vite"].includes(source));

export function useToolManagement(
  expanded: Partial<Record<ToolName, boolean>> = {},
  qoderTool: QoderTool = "qoder",
) {
  const { t } = useTranslation();
  const state = useToolManagementState();
  const {
    toolVersionsCache,
    busyTools,
    toolProgress,
    pendingUpgrades,
    batchAction,
    overviews,
    installReports,
    installationReportsPending,
  } = state;
  const toolVersions = toolVersionsCache?.data ?? EMPTY_TOOL_VERSIONS;
  const pendingUpgrade = pendingUpgrades[0] ?? null;
  // 多处安装冲突诊断结果：按工具存储，有冲突的工具会在其卡片下方展示。
  // 来源两路：顶部「诊断安装冲突」按钮一次性扫全部，或升级后版本未变时自动补诊。
  const [toolDiagnostics, setToolDiagnostics] = useState<
    Partial<Record<ToolName, ToolInstallation[]>>
  >({});
  const [isDiagnosingAll, setIsDiagnosingAll] = useState(false);

  const toolVersionByName = useMemo(() => {
    return new Map(toolVersions.map((tool) => [tool.name, tool]));
  }, [toolVersions]);

  const lastCheckedAt =
    toolVersionsCache && toolVersionsCache.at > 0 ? toolVersionsCache.at : null;
  const desktopCodex = Boolean(
    toolVersionByName.get("codex")?.desktop_installation,
  );
  const desktopCliReport = useDesktopCliInstallations(
    "codex",
    lastCheckedAt,
    desktopCodex && !installReports?.codex,
  );
  const installationInputs = TOOL_NAMES.map((tool) => {
    const info = toolVersionByName.get(tool);
    const report = installReports?.[tool];
    const usesWsl = info?.env_type === "wsl";
    const detectedInstalls = usesWsl
      ? []
      : (report?.installs ??
        toolDiagnostics[tool] ??
        (tool === "codex" && desktopCodex
          ? desktopCliReport.data?.installs
          : undefined));
    const checkIndependentUpdates =
      !usesWsl &&
      (detectedInstalls?.filter(({ source }) => source !== "desktop").length ??
        0) >
        (info?.desktop_installation ||
        info?.desktop_managed ||
        detectedInstalls?.some(({ source }) => source === "desktop")
          ? 0
          : 1);
    return { tool, report, usesWsl, detectedInstalls, checkIndependentUpdates };
  });
  const installationUpdates = useQueries({
    queries: installationInputs.map(
      ({ tool, detectedInstalls, usesWsl, checkIndependentUpdates }) => ({
        queryKey: [
          "tool-installation-updates",
          tool,
          lastCheckedAt,
          checkIndependentUpdates,
          detectedInstalls?.map(({ path, version, runnable }) => [
            path,
            version,
            runnable,
          ]),
        ],
        queryFn: () =>
          settingsApi.getToolInstallationUpdates(
            tool,
            undefined,
            checkIndependentUpdates,
          ),
        enabled:
          !usesWsl &&
          (Boolean(expanded[tool]) ||
            (!isOtherQoderEdition(tool, qoderTool) && checkIndependentUpdates)),
        staleTime: 30_000,
        retry: false,
      }),
    ),
  });
  const installationsByTool = Object.fromEntries(
    installationInputs.map((input, index) => [
      input.tool,
      { ...input, updates: installationUpdates[index] },
    ]),
  ) as Record<
    ToolName,
    (typeof installationInputs)[number] & {
      updates: (typeof installationUpdates)[number];
    }
  >;
  const {
    isLoadingTools,
    loadingTools,
    wslShellByTool,
    checkForUpdates,
    refreshToolVersions,
    handleToolShellChange,
    handleToolShellFlagChange,
  } = useToolVersionProbes(state);

  const batchEntries = TOOL_NAMES.flatMap((tool) => {
    const info = toolVersionByName.get(tool);
    if (
      isOtherQoderEdition(tool, qoderTool) ||
      busyTools.has(tool) ||
      loadingTools[tool]
    ) {
      return [];
    }
    const { checkIndependentUpdates, updates } = installationsByTool[tool];
    const previews = checkIndependentUpdates
      ? (updates.data ?? []).flatMap((entry) => {
          const plan = availableInstallationUpdate(entry);
          return plan
            ? [
                previewInstallationUpdate(
                  tool,
                  [entry.installation],
                  plan,
                  entry.latest_version,
                ),
              ]
            : [];
        })
      : [];
    const nodeBlockedPrimary = updates.data?.some(
      ({ installation, update_blocked_by_node }) =>
        installation.is_path_default && update_blocked_by_node,
    );
    const { report, detectedInstalls } = installationsByTool[tool];
    const primary =
      detectedInstalls?.find((copy) => copy.is_path_default) ??
      (detectedInstalls?.length === 1 ? detectedInstalls[0] : undefined);
    const npmDefault =
      isNodePackageManagerSource(report?.update_plan?.source) ||
      isNodePackageManagerSource(primary?.source) ||
      updates.data?.some(
        ({ installation, plan }) =>
          installation.is_path_default &&
          isNodePackageManagerSource(plan?.source),
      );
    const prereleaseBlockedPrimary =
      (isPrereleaseVersion(info?.latest_version) && (npmDefault || !report)) ||
      updates.data?.some(
        ({ installation, latest_version, plan }) =>
          installation.is_path_default &&
          !plan &&
          isPrereleaseVersion(latest_version),
      );
    const canUpdatePrimary =
      !prereleaseBlockedPrimary &&
      !isDesktopManagedTool(tool, overviews) &&
      !nodeBlockedPrimary &&
      !info?.update_blocked_by_node &&
      !info?.desktop_managed &&
      !installReports?.[tool]?.unmanaged &&
      !info?.manual_update_only &&
      isUpdateAvailable(info?.version, info?.latest_version);
    const primaryCovered = previews.some(({ installs, update_plan }) =>
      installs.some(
        (copy) => copy.is_path_default && copy.path === update_plan?.path,
      ),
    );
    const updateCount =
      previews.length + Number(canUpdatePrimary && !primaryCovered);
    return updateCount
      ? [
          {
            tool,
            previews,
            canUpdatePrimary: canUpdatePrimary && !primaryCovered,
            updateCount,
          },
        ]
      : [];
  });
  const updatableToolNames = batchEntries.map(({ tool }) => tool);
  const updatableDefaultToolNames = batchEntries
    .filter(({ canUpdatePrimary }) => canUpdatePrimary)
    .map(({ tool }) => tool);
  const batchPreviews = batchEntries.flatMap(({ previews }) => previews);
  const updatableCount = batchEntries.reduce(
    (count, { updateCount }) => count + updateCount,
    0,
  );
  const checkingIndependentUpdates = Object.values(installationsByTool).some(
    ({ tool, usesWsl, checkIndependentUpdates, updates }) =>
      !isOtherQoderEdition(tool, qoderTool) &&
      ((checkIndependentUpdates && updates.isFetching) ||
        (installationReportsPending &&
          !usesWsl &&
          isPrereleaseVersion(toolVersionByName.get(tool)?.latest_version))),
  );

  // 升级后自动补诊单个工具：静默后台执行。有冲突写入结果；无冲突则清掉该工具可能残留
  // 的过期冲突展示（外部卸载/修复后冲突可能已消失，不清会一直显示旧列表）。不弹 toast、
  // 不报错打扰——与用户主动点的全量诊断区别对待。
  const diagnoseToolSilently = useCallback(
    async (toolName: ToolName, installMethod?: InstallMethod) => {
      const commit = beginInstallationScan();
      try {
        const [report] = await (installMethod
          ? settingsApi.probeToolInstallations([toolName], false, installMethod)
          : settingsApi.probeToolInstallations([toolName]));
        // 没拿到报告代表状态未知，不能把它当成「没有其他安装」。
        if (!report) return false;
        // 同一份报告也是行上的路径 / 来源 / 「另有 N 处安装」：装完、升级完就刷新，
        // 不用等手动「检查更新」
        commit([report]);
        setToolDiagnostics((prev) => {
          if (report.is_conflict) {
            return { ...prev, [toolName]: report.installs };
          }
          // 无冲突：清掉残留;无旧结果则返回同引用，避免无谓 re-render。
          if (!(toolName in prev)) return prev;
          const next = { ...prev };
          delete next[toolName];
          return next;
        });
        return true;
      } catch (error) {
        console.error(
          `[useToolManagement] Auto-diagnose failed for ${toolName}`,
          error,
        );
        return false;
      }
    },
    [],
  );

  // 顶部按钮：一次性诊断全部 6 个工具，有冲突的写入各自卡片，
  // 全部无冲突时给一条 info toast。后端逐工具枚举所有安装并判定分歧。
  const handleDiagnoseAll = useCallback(async () => {
    setIsDiagnosingAll(true);
    const commit = beginInstallationScan();
    try {
      const reports = await settingsApi.probeToolInstallations([...TOOL_NAMES]);
      const next: Partial<Record<ToolName, ToolInstallation[]>> = {};
      let conflicts = 0;
      for (const report of reports) {
        if (report.is_conflict || hasDesktopInstallation(report.tool)) {
          if (report.installs.length > 0) {
            next[report.tool as ToolName] = report.installs;
          }
          if (report.is_conflict) conflicts += 1;
        }
      }
      commit(reports);
      setToolDiagnostics(next);
      if (conflicts === 0) {
        toast.info(t("settings.toolDiagnoseNoConflict"), { closeButton: true });
      } else {
        // 冲突列表在对应行里展开（AppsPage 看 toolDiagnostics 自动展开），这里只说一句
        toast.warning(
          t("settings.toolDiagnoseConflicts", { count: conflicts }),
          {
            closeButton: true,
          },
        );
      }
    } catch (error) {
      console.error("[useToolManagement] Diagnose all failed", error);
      toast.error(t("settings.toolDiagnoseFailed"), {
        description: extractErrorMessage(error) || undefined,
        closeButton: true,
      });
    } finally {
      setIsDiagnosingAll(false);
    }
  }, [t]);

  // 已通过必要的确认后，各工具独立提交、刷新和解锁；安装写入由后端串行调度。
  const executeRun = useCallback(
    async (
      toolNames: ToolName[],
      action: ToolLifecycleAction,
      wslOverrides: Record<string, WslShellPreference>,
      uninstallPlan?: ToolUninstallPlan,
      confirmedPlans: ToolUpgradePreview[] = [],
      installMethod?: InstallMethod,
      updatePlans?: ToolUpdatePlans,
    ) => {
      const isBatch =
        toolNames.length > 1 ||
        Object.entries(updatePlans ?? {}).some(
          ([tool, plans]) =>
            plans.length +
              Number(
                confirmedPlans.some(
                  (preview) => preview.tool === tool && !preview.update_plan,
                ),
              ) >
            1,
        );

      // 每个工具独立调用后端，一个失败不会中断其它工具。
      // soft=true 表示"命令成功执行但结果仍需用户介入"（版本没变/无法运行/卸载待核实），
      // 与命令本身报错（soft=false）区别对待：前者不算硬失败，toast 降级为 warning。
      const failures: {
        toolName: ToolName;
        detail: string;
        soft: boolean;
        kind?: "notRunnable" | "versionUnchanged" | "verificationIncomplete";
      }[] = [];
      let succeeded = 0;

      await Promise.all(
        toolNames.map(async (toolName) => {
          try {
            const previousTool = toolVersionByName.get(toolName);
            const previousVersion = previousTool?.version ?? null;
            const previousLatestVersion = previousTool?.latest_version ?? null;

            const nativeOnly = Boolean(
              installMethod && previousTool?.env_type === "wsl",
            );
            const probeInstallCopies = async () => {
              if (nativeOnly) {
                // Native install verification must not replace WSL row diagnostics.
                try {
                  return (
                    await settingsApi.probeToolInstallations(
                      [toolName],
                      true,
                      installMethod,
                    )
                  )[0]?.installs;
                } catch {
                  return undefined;
                }
              }
              return (await diagnoseToolSilently(toolName, installMethod))
                ? currentToolReport(toolName)?.installs
                : undefined;
            };
            const previousCopies =
              action === "install" &&
              (previousTool?.desktop_installation || installMethod)
                ? await probeInstallCopies()
                : undefined;

            const confirmation =
              action === "update"
                ? confirmedPlans.find((plan) => plan.tool === toolName)
                    ?.confirmation_token
                : null;
            const plans = updatePlans?.[toolName];
            if (plans) {
              // Run a separately confirmed default updater before secondary copies:
              // changing a secondary version invalidates the default's snapshot token.
              let earlierUpdateAttempted = false;
              const defaultPreview = confirmedPlans.find(
                (preview) => preview.tool === toolName && !preview.update_plan,
              );
              const defaultCopy =
                defaultPreview?.installs.find((copy) => copy.is_path_default) ??
                (defaultPreview?.installs.length === 1
                  ? defaultPreview.installs[0]
                  : undefined);
              if (
                defaultPreview &&
                (!defaultCopy ||
                  !defaultPreview.anchored ||
                  !defaultPreview.confirmation_token ||
                  !defaultPreview.installs.length)
              ) {
                failures.push({
                  toolName,
                  detail: t("appsPage.installVerificationIncomplete"),
                  soft: true,
                  kind: "verificationIncomplete",
                });
              } else if (defaultPreview) {
                earlierUpdateAttempted = true;
                try {
                  await settingsApi.runToolLifecycleAction(
                    [toolName],
                    action,
                    wslOverrides,
                    undefined,
                    defaultPreview.confirmation_token ?? undefined,
                  );
                  const read = await diagnoseToolSilently(toolName);
                  const updated = read
                    ? currentToolReport(toolName)?.installs.find(
                        (copy) => copy.path === defaultCopy?.path,
                      )
                    : undefined;
                  if (!updated?.runnable || !updated.version) {
                    failures.push({
                      toolName,
                      detail:
                        updated?.error ||
                        (updated
                          ? t("settings.toolNotRunnable")
                          : t("appsPage.installUpdateUnverified", {
                              path: defaultCopy?.path,
                            })),
                      soft: true,
                      kind: updated ? "notRunnable" : "verificationIncomplete",
                    });
                  } else if (updated.version === defaultCopy?.version) {
                    failures.push({
                      toolName,
                      detail: t("settings.toolActionVersionUnchanged", {
                        version: updated?.version ?? previousVersion,
                        latest: previousLatestVersion,
                      }),
                      soft: true,
                      kind: "versionUnchanged",
                    });
                  } else succeeded += 1;
                } catch (error) {
                  failures.push({
                    toolName,
                    detail: extractErrorMessage(error) || String(error),
                    soft: false,
                  });
                }
              }
              // The lifecycle lock is per tool. Run its confirmed copies in order.
              for (const plan of plans) {
                try {
                  const target = confirmedPlans.find(
                    (preview) => preview.update_plan === plan,
                  )?.target_version;
                  if (
                    earlierUpdateAttempted &&
                    target &&
                    (await diagnoseToolSilently(toolName))
                  ) {
                    const current = currentToolReport(toolName)?.installs.find(
                      (copy) => copy.real_path === plan.real_path,
                    );
                    if (current?.runnable && current.version === target) {
                      succeeded += 1;
                      continue;
                    }
                  }
                  earlierUpdateAttempted = true;
                  await settingsApi.runToolLifecycleAction(
                    [toolName],
                    action,
                    wslOverrides,
                    undefined,
                    undefined,
                    undefined,
                    plan,
                  );
                  const read = await diagnoseToolSilently(toolName);
                  const copy = read
                    ? currentToolReport(toolName)?.installs.find(
                        (install) => install.path === plan.path,
                      )
                    : undefined;
                  if (!copy?.runnable || !copy.version) {
                    failures.push({
                      toolName,
                      detail:
                        copy?.error ||
                        t("appsPage.installUpdateUnverified", {
                          path: plan.path,
                        }),
                      soft: true,
                      kind: "notRunnable",
                    });
                  } else if (
                    plan.target_version &&
                    copy.version !== plan.target_version
                  ) {
                    failures.push({
                      toolName,
                      detail: t("appsPage.installUpdateUnverified", {
                        path: plan.path,
                      }),
                      soft: true,
                      kind: "verificationIncomplete",
                    });
                  } else if (copy.version === plan.version) {
                    failures.push({
                      toolName,
                      detail: t("appsPage.installVersionUnchanged", {
                        path: copy.path,
                        version: copy.version,
                      }),
                      soft: true,
                      kind: "versionUnchanged",
                    });
                  } else {
                    succeeded += 1;
                  }
                } catch (error) {
                  failures.push({
                    toolName,
                    detail: `${plan.path}: ${extractErrorMessage(error) || String(error)}`,
                    soft: false,
                  });
                }
              }
              await refreshToolVersions([toolName], wslOverrides);
              return;
            }
            if (action === "uninstall") {
              await settingsApi.runToolLifecycleAction(
                [toolName],
                action,
                wslOverrides,
                uninstallPlan,
              );
            } else if (installMethod) {
              await settingsApi.runToolLifecycleAction(
                [toolName],
                action,
                wslOverrides,
                undefined,
                undefined,
                installMethod,
              );
            } else if (confirmation) {
              await settingsApi.runToolLifecycleAction(
                [toolName],
                action,
                wslOverrides,
                undefined,
                confirmation ?? undefined,
              );
            } else {
              await settingsApi.runToolLifecycleAction(
                [toolName],
                action,
                wslOverrides,
              );
            }
            if (
              (action === "install" || action === "uninstall") &&
              !nativeOnly
            ) {
              // Adding or removing a copy can change which executable the shell selects.
              invalidateToolInstallation(toolName);
              setToolDiagnostics((prev) => {
                const next = { ...prev };
                delete next[toolName];
                return next;
              });
              await refreshToolInstallations([toolName]);
            }
            const installedCopies =
              action === "install" ? await probeInstallCopies() : undefined;
            // 静默执行真正结束后刷新该工具版本，卡片立即反映结果。
            const refreshed = await refreshToolVersions(
              [toolName],
              wslOverrides,
            );
            const tool = refreshed.find((t) => t.name === toolName);
            if (action === "install") {
              const copies = installedCopies;
              if (tool?.desktop_installation || installMethod) {
                const runnableCopies = copies?.filter(
                  (install) =>
                    install.source !== "desktop" &&
                    install.source !== "official" &&
                    install.runnable &&
                    install.version &&
                    (toolName !== "opencode" ||
                      !installMethod ||
                      /^v?([2-9]|\d{2,})(?:\.|$)/i.test(
                        install.version.trim(),
                      )),
                );
                const source = installMethod?.startsWith("npm-")
                  ? "npm"
                  : installMethod === "pnpm-build"
                    ? "pnpm"
                    : installMethod === "cmd"
                      ? "powershell"
                      : installMethod;
                const verifiedCopies = runnableCopies?.filter(
                  (copy) =>
                    !source ||
                    copy.source === source ||
                    (toolName === "openclaw" &&
                      (installMethod === "curl" ||
                        installMethod === "powershell") &&
                      copy.source === "npm"),
                );
                const changedCopy =
                  previousCopies &&
                  verifiedCopies?.find(
                    (install) =>
                      !previousCopies.some(
                        (previous) =>
                          previous.runnable &&
                          previous.version === install.version &&
                          (!install.is_path_default ||
                            previous.is_path_default) &&
                          (previous.path === install.path ||
                            Boolean(
                              install.real_path &&
                                previous.real_path === install.real_path,
                            )),
                      ),
                  );
                if (changedCopy) {
                  succeeded += 1;
                  return;
                }
                const unclassifiedCopy =
                  previousCopies &&
                  installMethod &&
                  runnableCopies?.find(
                    (copy) =>
                      (["system", "unknown"].includes(copy.source) ||
                        (installMethod === "yarn" && copy.source === "npm") ||
                        (installMethod.startsWith("npm") &&
                          ["nvm", "fnm", "mise", "volta"].includes(
                            copy.source,
                          ))) &&
                      !previousCopies.some(
                        (previous) =>
                          previous.path === copy.path &&
                          previous.version === copy.version &&
                          previous.runnable,
                      ),
                  );
                if (unclassifiedCopy) {
                  // Discovery does not identify every installer. A new runnable CLI
                  // confirms installation, while its channel still needs verification.
                  toast.info(
                    t("appsPage.installSourceUnverified", {
                      path: unclassifiedCopy.path,
                    }),
                    { closeButton: true },
                  );
                  succeeded += 1;
                  return;
                }
                const existingCopy = verifiedCopies?.[0];
                if (existingCopy) {
                  failures.push({
                    toolName,
                    detail: previousCopies
                      ? t("appsPage.installVersionUnchanged", {
                          path: existingCopy.path,
                          version: existingCopy.version,
                        })
                      : existingCopy.path,
                    soft: true,
                    kind: previousCopies
                      ? "versionUnchanged"
                      : "verificationIncomplete",
                  });
                  return;
                }
                if (installMethod) {
                  failures.push({
                    toolName,
                    detail: t("settings.toolActionInstalledNotRunnable"),
                    soft: true,
                    kind: "verificationIncomplete",
                  });
                  return;
                }
              }
            }
            if (action === "uninstall") {
              const diagnosed = await diagnoseToolSilently(toolName);
              const warnings: string[] = [];
              if (!tool || !diagnosed) {
                warnings.push(t("settings.toolUninstallCheckFailed"));
              }
              if (
                uninstallPlan &&
                hermesUninstallMayLeaveFiles(uninstallPlan)
              ) {
                warnings.push(t("settings.toolUninstallHermesWindowsHint"));
              }
              const installedCopies = diagnosed
                ? (currentToolReport(toolName)?.installs ?? [])
                : [];
              const desktop = tool?.desktop_installation;
              const remaining = installedCopies
                .filter((copy) => !desktop || copy.source !== "desktop")
                .map((copy) => {
                  const source =
                    copy.source === "desktop"
                      ? t("appsPage.desktopInstallation")
                      : (getToolInstallSourceLabel(copy.source) ??
                        t("appsPage.installSourceUnknown"));
                  return [source, copy.version].filter(Boolean).join(" ");
                });
              if (desktop) {
                remaining.unshift(
                  ["Official", desktop.version].filter(Boolean).join(" "),
                );
              }
              if (
                remaining.length ||
                tool?.version ||
                tool?.installed_but_broken
              ) {
                toast.info(t("settings.toolUninstallRemaining"), {
                  description: [
                    toolDisplayName(toolName),
                    ...remaining,
                  ].join("\n"),
                  closeButton: true,
                });
              }
              if (warnings.length > 0) {
                failures.push({
                  toolName,
                  detail: warnings.join("\n"),
                  soft: true,
                });
                return;
              }
              succeeded += 1;
              return;
            }
            if (tool?.version) {
              const latestVersion =
                tool.latest_version ?? previousLatestVersion;
              const versionUnchangedAfterUpdate =
                action === "update" &&
                Boolean(previousVersion) &&
                tool.version === previousVersion &&
                isUpdateAvailable(tool.version, latestVersion);

              if (versionUnchangedAfterUpdate) {
                // 有些上游 updater 会在未实际改动版本时仍返回 0。这里用刷新后的
                // 当前版本 + latest_version 再确认一次，避免给用户误报升级成功。
                failures.push({
                  toolName,
                  detail: t("settings.toolActionVersionUnchanged", {
                    version: tool.version,
                    latest: latestVersion ?? t("common.unknown"),
                  }),
                  soft: true,
                  kind: "versionUnchanged",
                });
                void diagnoseToolSilently(toolName);
              } else {
                succeeded += 1;
                // 升级成功后无条件补诊：版本没变多半被另一处遮蔽，版本变了另一处也可能仍在，
                // 两种都要刷新冲突展示（diagnoseToolSilently 无冲突时会自动清旧）。
                if (action === "update") {
                  void diagnoseToolSilently(toolName);
                }
              }
            } else {
              // 命令退出码为 0、但刷新后仍探不到版本：多半是"装上了却跑不起来"
              // （如 openclaw 要求更高的 Node 版本）。refreshToolVersions 的 merge 已把
              // version 置空并写入后端 error，这里只需归类为软失败并展示原因。
              const detail =
                tool?.error?.trim() || t("settings.toolNotRunnable");
              failures.push({
                toolName,
                detail,
                soft: true,
                kind: "notRunnable",
              });
              if (action === "update") {
                void diagnoseToolSilently(toolName);
              }
            }
          } catch (error) {
            const detail = extractErrorMessage(error) || String(error);
            if (detail === "TOOL_ACTION_IN_PROGRESS") {
              toast.info(t("settings.toolActionInProgress"), {
                description: t("settings.toolActionInProgressDetail", {
                  tool: toolDisplayName(toolName),
                }),
                closeButton: true,
              });
              return;
            }
            console.error(
              `[useToolManagement] Failed to run tool action for ${toolName}`,
              error,
            );
            const collisionPath = npmBinCollisionPath(detail);
            const uninstallError =
              action === "uninstall"
                ? translateToolUninstallError(detail, t)
                : "";
            failures.push({
              toolName,
              detail: collisionPath
                ? t("settings.toolActionBinCollision", { path: collisionPath })
                : uninstallError || detail,
              soft: false,
            });
          } finally {
            toolLifecycle.release([toolName]);
          }
        }),
      );

      const actionLabel =
        action === "install"
          ? t("settings.toolInstall")
          : action === "uninstall"
            ? t("settings.toolUninstall")
            : t("settings.toolUpdate");

      if (failures.length === 0) {
        if (succeeded > 0) {
          toast.success(
            t("settings.toolActionDone", {
              count: succeeded,
              action: actionLabel,
            }),
            { closeButton: true },
          );
        }
        return;
      }

      // 批量场景每个失败只摘取错误末行（最相关），单工具场景给出完整详情。
      const lastLine = (text: string) => {
        const lines = text.trim().split("\n").filter(Boolean);
        return lines[lines.length - 1] ?? text;
      };
      const failureDescription = isBatch
        ? failures
            .map(
              (f) => `${toolDisplayName(f.toolName)}: ${lastLine(f.detail)}`,
            )
            .join("\n")
        : failures[0]?.detail;

      const hardFailures = failures.filter((f) => !f.soft);
      const allSoftVersionUnchanged =
        failures.length > 0 &&
        failures.every((f) => f.soft && f.kind === "versionUnchanged");

      const verificationIncomplete = failures.some(
        (failure) => failure.kind === "verificationIncomplete",
      );

      if (succeeded === 0 && hardFailures.length === 0) {
        // 命令均成功执行、但结果需要用户介入（版本没变 / 无法运行 / 卸载待核实）
        // → 降级为 warning 并解释原因。
        toast.warning(
          action === "uninstall"
            ? t("settings.toolUninstallWarningTitle")
            : verificationIncomplete
              ? t("appsPage.installVerificationIncomplete")
              : allSoftVersionUnchanged
                ? t("settings.toolActionVersionUnchangedTitle")
                : t("settings.toolActionInstalledNotRunnable"),
          {
            description: failureDescription || undefined,
            closeButton: true,
          },
        );
      } else if (succeeded === 0) {
        toast.error(
          t(
            action === "uninstall"
              ? "settings.toolUninstallFailed"
              : "settings.toolActionFailed",
          ),
          {
            description: failureDescription || undefined,
            closeButton: true,
          },
        );
      } else {
        // 部分成功：用 warning 汇总成败数量，详情列出失败的工具。
        toast.warning(
          t("settings.toolActionPartial", {
            succeeded,
            failed: failures.length,
            action: actionLabel,
          }),
          { description: failureDescription || undefined, closeButton: true },
        );
      }
    },
    [t, toolVersionByName, refreshToolVersions, diagnoseToolSilently],
  );

  // 单独升级与全部升级共用按工具加锁的入口，自动跳过已在处理的工具。
  const handleRunToolAction = useCallback(
    async (
      requestedTools: ToolName[],
      action: ToolLifecycleAction,
      options?: {
        fromBatchEntry?: boolean;
        uninstallPlan?: ToolUninstallPlan;
        installMethod?: InstallMethod;
        selectedPreviews?: ToolUpgradePreview[];
        defaultTools?: ToolName[];
      },
    ) => {
      // 确认可能发生在重新挂载的页面，执行与结果刷新均使用提交时的参数快照。
      const wslOverrides = Object.fromEntries(
        Object.entries(wslShellByTool).map(([name, pref]) => [
          name,
          { ...pref },
        ]),
      );
      const toolNames = toolLifecycle.reserve(requestedTools, action);
      if (toolNames.length === 0) return;
      // 锁移交给 executeRun 或确认队列后，由其负责释放；入口只释放未移交的工具。
      let toolsToRelease = toolNames;
      // 全部升级即使只剩一个工具，也在预检和执行期间显示进度。
      const fromBatchEntry = options?.fromBatchEntry ?? false;
      if (fromBatchEntry) {
        toolLifecycle.setBatchAction(action);
      }
      try {
        if (action === "install" || action === "uninstall") {
          toolsToRelease = [];
          await executeRun(
            toolNames,
            action,
            wslOverrides,
            options?.uninstallPlan,
            [],
            options?.installMethod,
          );
          return;
        }
        const selectedPreviews = (options?.selectedPreviews ?? []).filter(
          ({ tool }) => toolNames.some((name) => name === tool),
        );
        const unplannedTools = toolNames.filter((tool) => {
          if (!selectedPreviews.some((preview) => preview.tool === tool))
            return true;
          return (
            fromBatchEntry && Boolean(options?.defaultTools?.includes(tool))
          );
        });
        let reports: ToolInstallationReport[] = [];
        try {
          if (unplannedTools.length) {
            reports = await settingsApi.probeToolInstallations(
              unplannedTools,
              false,
              undefined,
              true,
            );
          }
        } catch (error) {
          console.error(
            "[useToolManagement] probeToolInstallations failed",
            error,
          );
          if (fromBatchEntry && unplannedTools.length > 1) {
            // Retry separately so one failing tool cannot cancel valid plans.
            const results = await Promise.allSettled(
              unplannedTools.map((tool) =>
                settingsApi.probeToolInstallations(
                  [tool],
                  false,
                  undefined,
                  true,
                ),
              ),
            );
            reports = results.flatMap((result, index) =>
              result.status === "fulfilled"
                ? result.value.filter(
                    (report) => report.tool === unplannedTools[index],
                  )
                : [],
            );
          } else if (!fromBatchEntry) {
            const hasMultipleCopies = unplannedTools.some(
              (tool) => (currentToolReport(tool)?.installs.length ?? 0) > 1,
            );
            if (hasMultipleCopies) {
              toast.warning(t("settings.toolDiagnoseFailed"), {
                description: extractErrorMessage(error) || undefined,
                closeButton: true,
              });
            } else {
              toolsToRelease = [];
              await executeRun(toolNames, action, wslOverrides);
            }
            return;
          }
        }
        const failedChecks = fromBatchEntry
          ? unplannedTools.filter(
              (tool) => !reports.some((report) => report.tool === tool),
            )
          : [];
        if (failedChecks.length) {
          toast.warning(t("settings.toolDiagnoseFailed"), {
            description: failedChecks.map(toolDisplayName).join("\n"),
            closeButton: true,
          });
        }
        const rejectedDefaults = reports
          .filter(
            (report) =>
              isNodePackageManagerSource(report.update_plan?.source) &&
              isPrereleaseVersion(
                toolVersionByName.get(report.tool)?.latest_version,
              ),
          )
          .map((report) => report.tool);
        if (rejectedDefaults.length) {
          toast.warning(t("appsPage.installPrereleaseUpdate"));
        }
        // Do not preview or execute the default twice when a selected plan covers it.
        reports = reports.filter((report) => {
          if (rejectedDefaults.includes(report.tool)) return false;
          const target =
            report.update_plan?.path ??
            report.installs.find((copy) => copy.is_path_default)?.path ??
            report.installs[0]?.path;
          return !selectedPreviews.some(
            (preview) =>
              preview.tool === report.tool &&
              preview.update_plan?.path === target &&
              target !== undefined,
          );
        });
        // 认不出安装渠道的原生安装（winget / Scoop / 手动下载的二进制等）不执行升级：
        // 退回 npm 只会另装一份 npm 版（#7650）。跳过并提示用原安装方式升级，其余照常。
        const unmanaged = reports.filter((r) => r.unmanaged);
        if (unmanaged.length > 0) {
          toast.warning(t("settings.toolUpgradeUnmanagedTitle"), {
            description: unmanaged
              .map((r) => {
                const defaultInstall =
                  r.installs.find((i) => i.is_path_default) ?? r.installs[0];
                return defaultInstall?.source === "desktop"
                  ? t("settings.toolUpgradeDesktopManagedDetail")
                  : t("settings.toolUpgradeUnmanagedDetail", {
                      tool: toolDisplayName(r.tool),
                      path: defaultInstall?.path ?? "",
                    });
              })
              .join("\n"),
            closeButton: true,
          });
        }
        const runnableTools = toolNames.filter(
          (name) =>
            (!rejectedDefaults.includes(name) &&
              !failedChecks.includes(name) &&
              !unmanaged.some((r) => r.tool === name)) ||
            selectedPreviews.some((preview) => preview.tool === name),
        );
        if (runnableTools.length === 0) return;
        toolsToRelease = toolNames.filter(
          (name) => !runnableTools.includes(name),
        );
        const eligibleReports = reports.filter(
          (report) =>
            !report.unmanaged &&
            runnableTools.some((tool) => tool === report.tool),
        );
        const needsConfirmation =
          selectedPreviews.length > 0 ||
          eligibleReports.some(({ needs_confirmation }) => needs_confirmation);
        // Once a batch requires confirmation, the preview describes the entire batch.
        const confirmationPreviews = needsConfirmation
          ? [...eligibleReports, ...selectedPreviews]
          : [];
        const updatePlans: ToolUpdatePlans = {};
        for (const tool of runnableTools) {
          const selected = selectedPreviews.flatMap((preview) =>
            preview.tool === tool && preview.update_plan
              ? [preview.update_plan]
              : [],
          );
          const planned = reports.find(
            (report) => report.tool === tool,
          )?.update_plan;
          const plans = [...(planned ? [planned] : []), ...selected];
          if (plans.length) updatePlans[tool] = plans;
        }
        if (!needsConfirmation) {
          await executeRun(
            runnableTools,
            action,
            wslOverrides,
            undefined,
            [],
            undefined,
            updatePlans,
          );
          return;
        }
        // 并发探测的确认按到达顺序排队，切页后也能继续确认或取消。
        toolLifecycle.queueUpgrade(
          {
            toolNames: runnableTools,
            plans: confirmationPreviews,
            updatePlans,
            fromBatchEntry,
            wslShellByTool: wslOverrides,
          },
          "held",
        );
      } finally {
        if (fromBatchEntry) {
          toolLifecycle.setBatchAction(null);
        }
        toolLifecycle.release(toolsToRelease);
      }
    },
    [executeRun, t, wslShellByTool],
  );

  const handleSelectInstallUpdate = useCallback(
    (tool: ToolName, installs: ToolInstallation[], plan: ToolUpdatePlan) => {
      if (plan.tool !== tool) return;
      toolLifecycle.queueUpgrade(
        {
          toolNames: [tool],
          plans: [previewInstallationUpdate(tool, installs, plan)],
          updatePlans: { [tool]: [plan] },
          fromBatchEntry: false,
          wslShellByTool,
        },
        "acquire",
      );
    },
    [wslShellByTool],
  );

  const handleConfirmUpgrade = useCallback(() => {
    if (!toolLifecycle.takeUpgrade(pendingUpgrade)) return;
    const {
      toolNames,
      plans,
      fromBatchEntry,
      wslShellByTool: wslOverrides,
      updatePlans,
    } = pendingUpgrade;
    if (fromBatchEntry) {
      toolLifecycle.setBatchAction("update");
    }
    void executeRun(
      toolNames,
      "update",
      wslOverrides,
      undefined,
      plans,
      undefined,
      updatePlans,
    ).finally(() => {
      if (fromBatchEntry) {
        toolLifecycle.setBatchAction(null);
      }
    });
  }, [pendingUpgrade, executeRun]);

  const handleCancelUpgrade = useCallback(() => {
    if (!toolLifecycle.takeUpgrade(pendingUpgrade)) return;
    toolLifecycle.release(pendingUpgrade.toolNames);
  }, [pendingUpgrade]);

  // 全量刷新和诊断仍等待升级结束；各工具的操作只受自身忙碌状态影响。
  const isAnyBusy = busyTools.size > 0;

  return {
    toolVersionByName,
    overviews,
    installReports,
    isLoadingTools,
    loadingTools,
    busyTools,
    toolProgress,
    batchAction,
    pendingUpgrade,
    updatableToolNames,
    updatableCount,
    batchPreviews,
    updatableDefaultToolNames,
    checkingIndependentUpdates,
    installationsByTool,
    toolDiagnostics,
    isDiagnosingAll,
    isAnyBusy,
    lastCheckedAt,
    wslShellByTool,
    checkForUpdates,
    retryToolDetection: (toolName: ToolName) =>
      refreshToolVersions([toolName], wslShellByTool, {
        refreshInstallations: true,
      }),
    handleToolShellChange,
    handleToolShellFlagChange,
    handleDiagnoseAll,
    handleRunToolAction,
    handleSelectInstallUpdate,
    handleConfirmUpgrade,
    handleCancelUpgrade,
  };
}
