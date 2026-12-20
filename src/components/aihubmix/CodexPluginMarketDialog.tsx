import { useTranslation } from "react-i18next";
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type ReactElement,
} from "react";
import { Search, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { CodexMarketProgress } from "@/components/aihubmix/CodexMarketProgress";
import {
  codexMarketError,
  codexPluginMarket,
  type CodexPluginCatalog,
  type CodexMarketPlugin,
  type CodexMarketProgress as MarketProgress,
} from "@/lib/codexPluginMarket";
import { setCodexDesktopPreferences } from "@/lib/codexDesktop";
import { toast } from "@/lib/toast";

// Both entry points share the same in-flight install, even after closing the dialog.
type Install = { token: symbol; progress: MarketProgress | null };
let active: Install | null = null;
const listeners = new Set<() => void>();
function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}
function publish(task: Install | null) {
  active = task;
  listeners.forEach((listener) => listener());
}

export function useMarketInstalling() {
  return useSyncExternalStore(subscribe, () => !!active);
}

type SearchablePlugin = Pick<
  CodexMarketPlugin,
  "name" | "displayName" | "description" | "author" | "tags"
>;

const officialCategories = [
  ["featured", "热门"],
  ["new-and-noteworthy", "新品推荐"],
  ["small-business", "小型企业"],
  ["real-estate", "Real Estate"],
  ["productivity", "效率"],
  ["communication", "沟通"],
  ["creativity", "创意"],
  ["developer-tools", "开发者工具"],
  ["healthcare", "医疗健康"],
  ["finance", "金融"],
  ["travel", "旅行"],
  ["entertainment", "娱乐"],
  ["education-and-research", "教育"],
  ["sales", "销售"],
  ["business-and-operations", "业务与运营"],
  ["data-and-analytics", "数据与分析"],
  ["scientific-research", "科学研究"],
  ["security", "安全"],
  ["other", "其他"],
] as const;

const officialCategorySlugs = new Set<string>(
  officialCategories.map(([slug]) => slug),
);

function categorySlug(category: string) {
  return category
    .trim()
    .toLowerCase()
    .replace(/&/g, "and")
    .replace(/\s+/g, "-");
}

function pluginMatches(plugin: SearchablePlugin, query: string) {
  const text = [
    plugin.displayName,
    plugin.name,
    plugin.description,
    plugin.author,
    ...(plugin.tags ?? []),
  ]
    .filter((part): part is string => typeof part === "string")
    .join(" ")
    .toLocaleLowerCase();
  return text.includes(query);
}

function pluginMatchesCategory(plugin: CodexMarketPlugin, category: string) {
  const slugs = (plugin.categories ?? []).map(categorySlug);
  return (
    slugs.includes(category) ||
    (category === "other" &&
      !slugs.some((slug) => officialCategorySlugs.has(slug)))
  );
}

export function CodexPluginMarketDialog({
  children,
}: {
  children: ReactElement;
}) {
  const [open, setOpen] = useState(false);
  return (
    <Dialog open={open} onOpenChange={setOpen}>
      <DialogTrigger asChild>{children}</DialogTrigger>
      {open && <PluginMarketContent />}
    </Dialog>
  );
}

function PluginMarketContent() {
  const { t } = useTranslation();
  const searchInput = useRef<HTMLInputElement>(null);
  const [catalog, setCatalog] = useState<CodexPluginCatalog | null>(null);
  const [query, setQuery] = useState("");
  const [category, setCategory] = useState("");
  const [visibleCount, setVisibleCount] = useState(80);
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [activationPending, setActivationPending] = useState(false);
  const task = useSyncExternalStore(subscribe, () => active);
  const marketProgress = task?.progress;
  const [cancelling, setCancelling] = useState(false);
  const attached = useRef(!!active);
  const gate = useRef(false);
  const mounted = useRef(true);

  const reload = useCallback(async () => {
    setLoading(true);
    setError("");
    try {
      const data = await codexPluginMarket.list();
      if (mounted.current) {
        setCatalog(data);
        if (data.localError) {
          setError(
            codexMarketError(
              data.localError,
              "无法读取本机插件状态，请刷新列表后重试。",
            ),
          );
        }
      }
      return !data.localError;
    } catch (cause) {
      if (mounted.current) {
        setCatalog(null);
        setError(
          codexMarketError(cause, "无法加载插件列表，请检查网络后重试。"),
        );
      }
      return false;
    } finally {
      if (mounted.current) setLoading(false);
    }
  }, []);

  useEffect(() => {
    mounted.current = true;
    if (!active) void reload();
    return () => {
      mounted.current = false;
    };
  }, [reload]);

  useEffect(() => {
    if (!task && attached.current) {
      attached.current = false;
      setCancelling(false);
      void reload();
    }
  }, [task, reload]);

  async function cancelDownload(channelId: number) {
    setCancelling(true);
    try {
      await codexPluginMarket.cancel(channelId);
    } catch {
      if (mounted.current && active?.progress?.channelId === channelId)
        setError("暂时无法取消下载，请重试。");
    } finally {
      if (mounted.current) setCancelling(false);
    }
  }

  const term = query.trim().toLocaleLowerCase();
  const matches = useMemo(
    () =>
      (catalog?.plugins ?? []).filter(
        (plugin) =>
          plugin.name !== "computer-use" &&
          (!category || pluginMatchesCategory(plugin, category)) &&
          pluginMatches(plugin, term),
      ),
    [catalog, category, term],
  );

  async function enableMarket() {
    if (gate.current || active) return;
    gate.current = true;
    setBusy("enable");
    setError("");
    setNotice("");
    try {
      await codexPluginMarket.enable();
      if (!mounted.current) return;
      const saved = setCodexDesktopPreferences({ plugins: true });
      setActivationPending(!saved);
      if ((await reload()) && mounted.current) {
        if (saved) setNotice("插件目录已启用。选择需要的插件安装。");
      }
    } catch (cause) {
      if (mounted.current)
        setError(
          codexMarketError(
            cause,
            "无法启用插件目录，请检查网络和 Codex 安装后重试。",
          ),
        );
    } finally {
      gate.current = false;
      if (mounted.current) setBusy(null);
    }
  }

  async function change(plugin: CodexMarketPlugin) {
    if (gate.current || active || !catalog || plugin.installed === null) return;
    gate.current = true;
    setBusy(plugin.id);
    setError("");
    setNotice("");
    try {
      let saved = true;
      if (plugin.installed) await codexPluginMarket.uninstall(plugin.id);
      else {
        const token = Symbol();
        publish({ token, progress: null });
        await codexPluginMarket.install(
          plugin.id,
          catalog.revision,
          (progress) => {
            if (active?.token === token) publish({ token, progress });
          },
        );
        saved = setCodexDesktopPreferences({ plugins: true });
        if (mounted.current) setActivationPending(!saved);
        else if (saved) toast.success("插件已安装，请新建会话或重启 Codex。");
        else toast.warning("插件已安装，但启用偏好保存失败。");
      }
      if (!mounted.current) return;
      setCatalog(
        (old) =>
          old && {
            ...old,
            plugins: plugin.localOnly
              ? old.plugins.filter((item) => item.id !== plugin.id)
              : old.plugins.map((item) =>
                  item.id === plugin.id
                    ? { ...item, installed: !plugin.installed }
                    : item,
                ),
          },
      );
      setNotice(
        !saved
          ? "插件已安装。"
          : !plugin.installed && plugin.requiresAuth
            ? "已安装。请在桌面端连接自己的服务账号，再新建会话使用。"
            : plugin.installed
              ? "已卸载。请新建会话或重启 Codex 以更新插件。"
              : "已安装。请新建会话或重启 Codex 以加载插件。",
      );
    } catch (cause) {
      if (cause === "CODEX_MARKET_CANCELLED") {
        if (mounted.current) setNotice("下载已取消。");
        else toast.info("插件下载已取消。");
      } else {
        const message = codexMarketError(
          cause,
          "操作未能确认，请刷新列表检查状态后再试。",
        );
        if (mounted.current) setError(message);
        else toast.error(message);
      }
    } finally {
      gate.current = false;
      if (!plugin.installed) publish(null);
      if (mounted.current) {
        setBusy(null);
      }
    }
  }

  return (
    <DialogContent
      className="w-[calc(100vw-2rem)] max-w-2xl overflow-hidden"
      onOpenAutoFocus={(event) => {
        event.preventDefault();
        searchInput.current?.focus();
      }}
      onEscapeKeyDown={(event) => {
        if (gate.current && !active) event.preventDefault();
      }}
    >
      <DialogHeader>
        <div className="flex items-center justify-between gap-3">
          <DialogTitle>{t("simple.pluginDialog.title")}</DialogTitle>
          <DialogClose asChild>
            <Button
              type="button"
              variant="ghost"
              size="icon"
              aria-label={t("simple.pluginDialog.close")}
              title={t("simple.pluginDialog.close")}
              disabled={!!busy && !task}
            >
              <X aria-hidden="true" className="h-4 w-4" />
            </Button>
          </DialogClose>
        </div>
        <DialogDescription>
          {t("simple.pluginDialog.restart")}
        </DialogDescription>
        <p className="text-caption text-fg-3">
          {t("simple.pluginDialog.safety")}
        </p>
      </DialogHeader>
      <div className="min-h-0 space-y-3 overflow-y-auto px-6 pb-6">
        <label className="relative block">
          <Search
            aria-hidden="true"
            className="pointer-events-none absolute left-3 top-1/2 h-4 w-4 -translate-y-1/2 text-fg-3"
          />
          <Input
            ref={searchInput}
            aria-label={t("simple.pluginDialog.search")}
            placeholder={t("simple.pluginDialog.searchHint")}
            className="pl-9"
            value={query}
            onChange={(event) => {
              setQuery(event.target.value);
              setVisibleCount(80);
            }}
          />
        </label>
        <div className="flex flex-wrap items-center gap-2">
          <select
            aria-label={t("simple.pluginDialog.category")}
            className="h-8 min-w-32 rounded-control border border-border bg-surface px-2 text-caption text-fg-1"
            value={category}
            onChange={(event) => {
              setCategory(event.target.value);
              setVisibleCount(80);
            }}
          >
            <option value="">{t("simple.pluginDialog.all")}</option>
            {officialCategories.map(([slug, label]) => (
              <option key={slug} value={slug}>
                {label}
              </option>
            ))}
          </select>
          <Button
            className="ms-auto"
            variant="outline"
            size="compact"
            disabled={!!busy || loading || catalog?.revision === ""}
            onClick={() => void enableMarket()}
          >
            {busy === "enable" ? "正在启用…" : "启用插件目录"}
          </Button>
        </div>
        {loading && !task && (
          <p role="status" className="text-body text-fg-3">
            {t("simple.pluginDialog.loading")}
          </p>
        )}
        {task && (
          <div className="flex items-center gap-2">
            <div className="min-w-0 flex-1">
              <CodexMarketProgress progress={marketProgress ?? null} />
            </div>
            {marketProgress?.channelId != null &&
              marketProgress.phase !== "registering" && (
                <Button
                  variant="outline"
                  size="compact"
                  disabled={cancelling}
                  onClick={() => void cancelDownload(marketProgress.channelId!)}
                >
                  {cancelling ? "正在取消…" : "取消下载"}
                </Button>
              )}
          </div>
        )}
        {activationPending && (
          <div
            role="alert"
            className="flex flex-wrap items-center gap-2 text-caption text-destructive"
          >
            {t("simple.pluginDialog.preferencesFailed")}
            <Button
              variant="outline"
              size="compact"
              disabled={!!busy || loading}
              onClick={() => {
                if (setCodexDesktopPreferences({ plugins: true })) {
                  setActivationPending(false);
                  setNotice("偏好已保存。请重启 Codex 以加载插件。");
                }
              }}
            >
              {t("simple.pluginDialog.retrySave")}
            </Button>
          </div>
        )}
        {(error || catalog?.revision === "") && (
          <div
            role="alert"
            className="flex flex-wrap items-center gap-2 text-caption text-destructive"
          >
            {error || "插件目录暂不可用，仅显示本机已安装的插件。"}
            <Button
              variant="outline"
              size="compact"
              onClick={() => void reload()}
              disabled={!!busy || loading}
            >
              {t("simple.pluginDialog.refresh")}
            </Button>
          </div>
        )}
        {notice && (
          <p role="status" className="text-caption text-fg-2">
            {notice}
          </p>
        )}
        {!loading && catalog && (
          <>
            <p className="text-caption text-fg-3">
              {matches.length > visibleCount
                ? t("simple.pluginDialog.showing", {
                    total: matches.length,
                    shown: visibleCount,
                  })
                : t("simple.pluginDialog.found", { total: matches.length })}
            </p>
            {!matches.length && (
              <p className="py-6 text-center text-body text-fg-3">
                {t("simple.pluginDialog.noResults")}
              </p>
            )}
            <ul
              hidden={!matches.length}
              className="divide-y divide-border rounded-panel border border-border"
            >
              {matches.slice(0, visibleCount).map((plugin) => (
                <li
                  key={plugin.id}
                  className="flex items-center gap-3 px-4 py-3"
                >
                  <div className="min-w-0 flex-1">
                    <p className="truncate text-body font-medium text-fg-1">
                      {plugin.displayName || plugin.name}
                    </p>
                    {plugin.description && (
                      <p className="mt-1 line-clamp-2 text-caption text-fg-3">
                        {plugin.description}
                      </p>
                    )}
                    <p className="mt-1 text-caption text-fg-3">
                      {plugin.author ? `${plugin.author} · ` : ""}
                      {plugin.requiresAuth
                        ? "可能需要授权"
                        : "授权要求以插件说明为准"}
                    </p>
                  </div>
                  <Button
                    variant="outline"
                    size="compact"
                    disabled={!!busy || plugin.installed === null}
                    onClick={() => void change(plugin)}
                  >
                    {busy === plugin.id
                      ? "处理中…"
                      : plugin.installed === null
                        ? "启用后查看"
                        : plugin.installed
                          ? "卸载"
                          : "安装"}
                  </Button>
                </li>
              ))}
            </ul>
            {matches.length > visibleCount && (
              <Button
                variant="outline"
                className="w-full"
                onClick={() => setVisibleCount((count) => count + 80)}
              >
                {t("simple.pluginDialog.more")}
              </Button>
            )}
          </>
        )}
      </div>
    </DialogContent>
  );
}
