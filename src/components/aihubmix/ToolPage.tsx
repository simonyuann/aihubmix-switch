import { useTranslation } from "react-i18next";
import { proxyApi } from "@/lib/api/proxy";
import { proxyKeys, useAppMode, useProxyStatusQuery } from "@/lib/query/proxy";
import type { StartupAttachFailure } from "@/types/proxy";
import { useRef, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { invoke } from "@tauri-apps/api/core";
import { ChevronDown, Layers, Plus, RefreshCw, Undo2, X } from "lucide-react";
import { APP_IDS } from "@/config/appSpecs";
import { AppPageHeader } from "@/components/shell/AppPageHeader";
import { APP_DISPLAY_NAME, AppGlyph } from "@/components/shell/AppGlyph";
import { ProviderCard } from "@/components/providers/ProviderCard";
import { ProviderIconBox } from "@/components/ProviderIconBox";
import { Button } from "@/components/ui/button";
import { SegmentedControl } from "@/components/ui/segmented-control";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogFooter,
  DialogTitle,
} from "@/components/ui/dialog";
import { settingsApi } from "@/lib/api/settings";
import { dispatch, type GroupInfo, type KeyInfo } from "@/lib/api/aihubmix";
import type { AppId } from "@/lib/api";
import type { Provider } from "@/types";
import { ApplyApiDialog } from "./ApplyApiDialog";
import { groupBrandIcon } from "./groupBrandIcon";
import { AnnouncementBanner } from "./Announcements";
import { HomeGroupRow } from "./HomeGroupRow";
import { CodexDesktopControls } from "./CodexDesktopControls";
import { ClaudeDesktopControls } from "./ClaudeDesktopControls";
import { friendlyError } from "./friendlyError";
interface ToolCard {
  provider: Provider;
  configured: boolean;
  keyMasked: string;
  verificationPending?: boolean;
  platform?: string;
  groupId?: number;
  selectedKeyId?: number | null;
  imageModel?: string | null;
  inLive?: boolean | null;
}
interface ToolCards {
  cards: ToolCard[];
  groups: GroupInfo[];
  currentProviderId: string | null;
  codexDirect?: boolean;
  warning?: string;
}
export function ToolPage({
  app,
  onOpenProviders,
  onOpenAnnouncements,
  simple = false,
  onSelectApp,
  startupFailure,
  otherProviders = false,
  onDismissStartupFailure,
}: {
  app: AppId;
  onOpenProviders?: () => void;
  onOpenAnnouncements?: () => void;
  simple?: boolean;
  onSelectApp?: (app: AppId) => void;
  startupFailure?: StartupAttachFailure;
  otherProviders?: boolean;
  onDismissStartupFailure?: () => void;
}) {
  const { t } = useTranslation();
  const client = useQueryClient();
  const [selectingTool, setSelectingTool] = useState(false);
  const {
    data,
    isPending,
    error: loadError,
    refetch,
  } = useQuery({
    queryKey: ["tool-cards", app],
    networkMode: "always",
    refetchOnReconnect: "always",
    queryFn: () => dispatch<ToolCards>("tool-cards", { app }),
  });
  const codexHome = simple && app === "codex";
  // Check the live mode even when the saved Codex preference is direct.
  const routed =
    simple && (app === "codex" || app === "claude" || app === "claude-desktop");
  const mode = useAppMode(app, routed);
  const proxy = useProxyStatusQuery(routed);
  const modeView =
    mode.isError || mode.isPlaceholderData ? undefined : mode.data;
  const statusKnown = modeView && !proxy.isError && !!proxy.data;
  const attached =
    statusKnown &&
    proxy.data?.running &&
    modeView?.attached &&
    (modeView.mode === "route" || modeView.mode === "stack");
  const prefersDirect = codexHome && data?.codexDirect === true;
  const currentCodexGroup = codexHome
    ? data?.cards.find(
        (card) =>
          card.groupId != null && card.provider.id === data.currentProviderId,
      )
    : undefined;
  // The local server can be running for another tool. Only Codex takeover
  // conflicts with a direct Codex configuration.
  const codexTakenOver =
    modeView?.attached ||
    (proxy.data?.running &&
      proxy.data.active_targets?.some((target) => target.app_type === "codex"));
  const directActive = !!(
    prefersDirect &&
    currentCodexGroup &&
    statusKnown &&
    !loadError &&
    !codexTakenOver &&
    modeView.mode === "direct" &&
    modeView.directProviderId === currentCodexGroup.provider.id
  );
  const directSelected = currentCodexGroup
    ? directActive
    : prefersDirect && !codexTakenOver;
  const interrupted =
    routed && startupFailure?.appType === app && !attached && !directActive;
  const rememberedGroup = data?.cards.find(
    (card) =>
      card.groupId != null && card.provider.id === modeView?.routeProviderId,
  );
  const canReconnect =
    otherProviders || (!!rememberedGroup && !startupFailure?.stack);
  const [editing, setEditing] = useState<ToolCard | null>(null);
  const [removing, setRemoving] = useState<ToolCard | null>(null);
  const [replacement, setReplacement] = useState("");
  const needsReplacement =
    removing != null &&
    (removing.provider.id === data?.currentProviderId ||
      removing.inLive === true);
  const alternatives = (data?.cards ?? []).filter(
    (card) =>
      card.provider.id !== removing?.provider.id &&
      card.configured &&
      !card.verificationPending,
  );
  const validReplacement = alternatives.some(
    (card) => card.provider.id === replacement,
  );
  const [keyId, setKeyId] = useState("");
  const [adding, setAdding] = useState(false);
  const [groupId, setGroupId] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [imagegenNote, setImagegenNote] = useState("");
  const [apply, setApply] = useState(false);
  const gate = useRef(false);
  const keyQuery = useQuery({
    queryKey: ["platform-keys"],
    queryFn: () => dispatch<KeyInfo[]>("keys"),
    enabled: editing !== null,
  });
  const keys = (keyQuery.data ?? []).filter(
    (key) =>
      !key.local &&
      key.id > 0 &&
      key.status === "active" &&
      (key.expiresAt == null || Date.parse(key.expiresAt) > Date.now()) &&
      !(
        key.quota != null &&
        key.quota > 0 &&
        (key.quotaUsed ?? 0) >= key.quota
      ) &&
      key.groupId === editing?.groupId,
  );
  const validSelection =
    !keyQuery.error && keys.some((key) => String(key.id) === keyId);
  const groups = data?.groups ?? [];
  const officialCodex =
    app === "codex"
      ? data?.cards.find(
          (card) =>
            card.provider.category === "official" && card.groupId == null,
        )
      : undefined;
  const availableGroups = groups.filter(
    (group) => !data?.cards.some((card) => card.groupId === group.id),
  );
  const groupAdded = (id: number) =>
    data?.cards.some((card) => card.groupId === id);
  async function refreshConnection({ refreshCards = true } = {}) {
    await Promise.all([
      refreshCards && refetch(),
      client.invalidateQueries({ queryKey: ["providers", app] }),
      client.invalidateQueries({ queryKey: proxyKeys.status }),
      client.invalidateQueries({ queryKey: proxyKeys.takeoverStatus }),
    ]);
  }

  async function changeCodexConnection(direct: boolean, reconnect = false) {
    if (
      !codexHome ||
      !data ||
      loadError ||
      gate.current ||
      (!reconnect && direct === directSelected && direct === prefersDirect)
    )
      return;
    gate.current = true;
    setBusy(true);
    setError("");
    setNotice("");
    setImagegenNote("");
    try {
      const { restartRequired } = await dispatch<{ restartRequired: boolean }>(
        "set-codex-connection",
        { app: "codex", direct, providerId: data.currentProviderId ?? null },
      );
      // This command preserves the selected group and its binding. Do not
      // wait for a network round trip to show a completed local change.
      const queryKey = ["tool-cards", app] as const;
      await client.cancelQueries({ queryKey, exact: true });
      client.setQueryData<ToolCards>(queryKey, (current) =>
        current && current.currentProviderId === data.currentProviderId
          ? { ...current, codexDirect: direct }
          : current,
      );
      await refreshConnection({ refreshCards: false });
      if (restartRequired && startupFailure) onDismissStartupFailure?.();
      setNotice(
        restartRequired
          ? t("simple.codexConnection.restart")
          : t("simple.codexConnection.saved"),
      );
    } catch (cause) {
      setError(friendlyError(cause, t("simple.codexConnection.failed")));
      if (!reconnect) void refetch();
      await refreshConnection({ refreshCards: false });
    } finally {
      gate.current = false;
      setBusy(false);
    }
  }

  function reconnectGroup(card: ToolCard) {
    if (modeView?.mode === "stack" && otherProviders) return reconnectRoute();
    if (
      !startupFailure &&
      modeView?.mode === "route" &&
      modeView.routeProviderId === card.provider.id &&
      card === currentCodexGroup &&
      (card.configured || (card.selectedKeyId ?? 0) > 0)
    )
      return changeCodexConnection(false, true);
    return operate(card, true);
  }

  // Startup may already have fallen back to a different direct or official
  // provider. Restore the remembered route, never reapply that fallback.
  async function reconnectRoute() {
    if (gate.current) return;
    if (!otherProviders) {
      if (rememberedGroup && !startupFailure?.stack)
        await operate(rememberedGroup, true);
      return;
    }
    gate.current = true;
    setBusy(true);
    setError("");
    setNotice("");
    try {
      await proxyApi.setProxyTakeoverForApp(
        app,
        true,
        startupFailure?.stack ?? modeView?.mode === "stack",
        modeView?.routeProviderId,
      );
      await refreshConnection();
      onDismissStartupFailure?.();
    } catch (cause) {
      setError(friendlyError(cause, t("simple.reconnectFailed")));
    } finally {
      gate.current = false;
      setBusy(false);
    }
  }

  function edit(card: ToolCard) {
    setKeyId(card.selectedKeyId ? String(card.selectedKeyId) : "");
    setError("");
    setEditing(card);
  }
  function openAddGroup() {
    setError("");
    setGroupId(String(availableGroups[0]?.id ?? ""));
    setAdding(true);
    void refetch();
  }
  async function createCard() {
    if (gate.current || !groupId) return;
    gate.current = true;
    setBusy(true);
    setError("");
    setNotice("");
    setImagegenNote("");
    try {
      await dispatch("create-tool-card", { app, groupId: Number(groupId) });
      await Promise.all([
        refetch(),
        client.invalidateQueries({ queryKey: ["platform-keys"] }),
      ]);
      setAdding(false);
      setNotice(t("simple.added"));
    } catch (e) {
      setError(friendlyError(e, t("simple.addFailed")));
    } finally {
      gate.current = false;
      setBusy(false);
    }
  }
  function confirmRemoval(card: ToolCard) {
    setError("");
    setNotice("");
    setReplacement("");
    setRemoving(card);
  }
  async function removeCard() {
    if (!removing || gate.current || (needsReplacement && !validReplacement))
      return;
    gate.current = true;
    setBusy(true);
    setError("");
    try {
      const result = await dispatch<{ warnings?: string[] }>(
        "remove-tool-card",
        {
          app,
          groupId: removing.groupId,
          providerId: removing.provider.id,
          ...(needsReplacement ? { replacementId: replacement } : {}),
        },
      );
      setRemoving(null);
      setNotice(
        [
          t("simple.removed"),
          ...(result?.warnings ?? []).map((w) =>
            friendlyError(w, t("simple.incomplete")),
          ),
        ].join(" "),
      );
    } catch (e) {
      setError(friendlyError(e, t("simple.removeFailed")));
    } finally {
      await refreshConnection();
      gate.current = false;
      setBusy(false);
    }
  }
  async function changeImageModel(card: ToolCard, model: string | null) {
    if (gate.current || card.provider.id !== data?.currentProviderId) return;
    gate.current = true;
    setBusy(true);
    setError("");
    setNotice("");
    try {
      const result = await dispatch<{
        model: string | null;
        restartRequired: boolean;
      }>("set-tool-image-model", {
        app,
        groupId: card.groupId,
        providerId: card.provider.id,
        model,
      });
      client.setQueryData<ToolCards>(
        ["tool-cards", app],
        (old) =>
          old && {
            ...old,
            cards: old.cards.map((item) =>
              item.provider.id === card.provider.id
                ? { ...item, imageModel: result.model }
                : item,
            ),
          },
      );
      setNotice(
        result.restartRequired
          ? t("simple.savedRestart")
          : t("simple.imageSaved"),
      );
    } catch (e) {
      setError(friendlyError(e, t("simple.imageSaveFailed")));
      await client.invalidateQueries({
        queryKey: ["tool-image-models", card.provider.id],
      });
    } finally {
      await refetch();
      gate.current = false;
      setBusy(false);
    }
  }
  async function operate(card: ToolCard, start: boolean, selectedKey?: string) {
    if (gate.current) return;
    gate.current = true;
    setBusy(true);
    setError("");
    setNotice("");
    setImagegenNote("");
    try {
      const result = await dispatch<{
        warnings?: string[];
        selectedModel?: string | null;
      }>(start ? "start-tool-card" : "save-tool-key", {
        app,
        providerId: card.provider.id,
        ...(selectedKey ? { keyId: Number(selectedKey) } : {}),
      });
      setEditing(null);
      setKeyId("");
      if (start && app === "codex" && card.provider.category !== "official") {
        try {
          const setup = await invoke<{ status: string }>(
            "codex_imagegen_guide",
          );
          setImagegenNote(
            setup.status === "written"
              ? t("simple.cliSetup")
              : t("simple.cliFailed"),
          );
        } catch {
          setImagegenNote(t("simple.cliUnknown"));
        }
      }
      const name = card.provider.name;
      const success = !start
        ? t("simple.keySaved")
        : app === "codex" && card.provider.category === "official"
          ? t("simple.switchedOfficial", { name })
          : app === "dsh"
            ? t("simple.dshEnabled", { name })
            : [
                t("simple.switched", { name }),
                result.selectedModel &&
                  t("simple.chosenModel", { model: result.selectedModel }),
                app === "codex"
                  ? t("simple.codexRestart")
                  : t("simple.pickModel", { name: APP_DISPLAY_NAME[app] }),
              ]
                .filter(Boolean)
                .join(" ");
      setNotice(success);
      if (result?.warnings?.length) {
        const messages = result.warnings.map((warning) =>
          friendlyError(warning, t("simple.incomplete")),
        );
        setNotice((notice) => `${notice} ${[...new Set(messages)].join(" ")}`);
      }
      await refreshConnection();
      if (start && startupFailure) onDismissStartupFailure?.();
    } catch (e) {
      setError(friendlyError(e, t("simple.operationFailed")));
      if (start && routed) await refreshConnection();
    } finally {
      gate.current = false;
      setBusy(false);
    }
  }
  const feedback = (
    <>
      {error && !editing && !adding && !removing && (
        <p
          role="alert"
          className="basis-full break-words text-body text-destructive"
        >
          {error}
        </p>
      )}
      {notice && (
        <p role="status" className="basis-full text-body text-fg-2">
          {notice}
        </p>
      )}
    </>
  );
  return (
    <>
      <AppPageHeader
        className={simple ? "aihub-home-header" : undefined}
        title={simple ? t("simple.home") : APP_DISPLAY_NAME[app]}
        variant={simple ? "page" : "app"}
        icon={simple ? undefined : <AppGlyph app={app} size={22} />}
        actions={
          <>
            {onOpenProviders && (
              <Button variant="outline" onClick={onOpenProviders}>
                {t("simple.otherProviders")}
              </Button>
            )}
            {!simple && (
              <Button
                variant="outline"
                disabled={busy || isPending || !!loadError}
                onClick={openAddGroup}
              >
                {t("simple.addGroup")}
              </Button>
            )}
            {!simple && (
              <Button onClick={() => setApply(true)}>
                {t("simple.applyApi")}
              </Button>
            )}
          </>
        }
      />
      {simple && onOpenAnnouncements && (
        <AnnouncementBanner onOpen={onOpenAnnouncements} />
      )}
      <main
        id="main-content"
        className={`aihub-page-enter min-h-0 flex-1 overflow-y-auto scroll-stable px-6 py-6${simple ? " aihub-home" : ""}`}
      >
        {app === "dsh" && (
          <p className="mb-4 text-body text-fg-3">{t("simple.dshHint")}</p>
        )}
        {simple && (
          <section
            className="aihub-tool-panel"
            aria-labelledby="current-tool-name"
          >
            <h2 id="current-tool-name" className="aihub-tool-name">
              <button
                type="button"
                className="inline-flex max-w-full items-center gap-2 rounded-control text-start focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                onClick={() => setSelectingTool(true)}
                aria-haspopup="dialog"
                aria-expanded={selectingTool}
                aria-label={t("simple.chooseTool", {
                  name: APP_DISPLAY_NAME[app],
                })}
              >
                <AppGlyph app={app} size={28} />
                {APP_DISPLAY_NAME[app]}
                <ChevronDown
                  aria-hidden="true"
                  size={18}
                  className="shrink-0 text-fg-3"
                />
              </button>
            </h2>
            {app === "codex" && <CodexDesktopControls />}
            {app === "claude-desktop" && <ClaudeDesktopControls />}
          </section>
        )}
        {codexHome && (
          <div className="mb-5 flex flex-wrap items-center gap-x-4 gap-y-2">
            <SegmentedControl<"local" | "direct">
              aria-label={t("simple.codexConnection.label")}
              size="sm"
              value={directSelected ? "direct" : "local"}
              onValueChange={(value) =>
                void changeCodexConnection(value === "direct")
              }
              items={[
                {
                  value: "local",
                  label: t("simple.codexConnection.local"),
                  disabled: busy || !data || !!loadError,
                },
                {
                  value: "direct",
                  label: t("simple.codexConnection.direct"),
                  disabled: busy || !data || !!loadError,
                },
              ]}
            />
            <p className="min-w-0 flex-1 basis-64 text-caption text-fg-2">
              {directSelected
                ? t("simple.codexConnection.directHint")
                : t("simple.codexConnection.localHint")}
            </p>
            {feedback}
          </div>
        )}
        {simple && (
          <div className="mb-2 flex flex-wrap items-center justify-between gap-3">
            <div>
              <h2 className="text-title font-semibold">{t("simple.groups")}</h2>
            </div>
            <div className="flex flex-wrap items-center gap-2">
              <Button
                variant="outline"
                disabled={busy || isPending || !!loadError}
                onClick={openAddGroup}
              >
                <Plus aria-hidden="true" className="h-4 w-4" />
                {t("simple.addGroup")}
              </Button>
            </div>
          </div>
        )}
        {interrupted && (
          <div
            role="alert"
            className="mb-3 flex flex-wrap items-center gap-2 rounded-panel bg-warning-soft px-3 py-2 text-body text-warning-text"
          >
            <span className="min-w-0 flex-1">
              {t("simple.routeFallback", { name: APP_DISPLAY_NAME[app] })}
            </span>
            {mode.isError ? (
              <Button
                size="compact"
                variant="outline"
                disabled={busy || mode.isFetching}
                onClick={() => void refreshConnection()}
              >
                {t("simple.refreshStatus")}
              </Button>
            ) : canReconnect ? (
              <Button
                size="compact"
                variant="outline"
                disabled={busy || !modeView}
                onClick={() => void reconnectRoute()}
              >
                <RefreshCw className="h-3.5 w-3.5" aria-hidden="true" />
                {t("simple.reconnect")}
              </Button>
            ) : (
              <span>{t("simple.selectAgain")}</span>
            )}
            <Button
              size="icon"
              variant="ghost"
              aria-label={t("simple.dismiss")}
              onClick={onDismissStartupFailure}
            >
              <X className="h-4 w-4" aria-hidden="true" />
            </Button>
          </div>
        )}
        <div className={simple ? "aihub-group-list" : "space-y-3"}>
          {isPending && (
            <p role="status" className="text-body text-fg-3">
              {t("simple.groupsLoading")}
            </p>
          )}
          {loadError && (
            <div role="alert" className="text-body text-destructive">
              {friendlyError(loadError, t("simple.groupsError"))}{" "}
              <Button variant="outline" onClick={() => void refetch()}>
                {t("simple.retry")}
              </Button>
            </div>
          )}
          {data?.warning && (
            <p role="alert" className="text-body text-fg-3">
              {friendlyError(data.warning, t("simple.groupsUnavailable"))}{" "}
              <Button variant="outline" onClick={() => void refetch()}>
                {t("simple.retry")}
              </Button>
            </p>
          )}
          {data?.cards
            .filter((card) => !simple || card.groupId != null)
            .map((card) => {
              const current =
                app !== "dsh" && card.provider.id === data.currentProviderId;
              // The backend supplies the group's current platform separately;
              // public cards deliberately omit provider metadata and secrets.
              // Unknown or conversion platforms must not promise a rewrite.
              const canReapplyCodex =
                current &&
                app === "codex" &&
                card.groupId != null &&
                ["openai", "openai_responses"].includes(
                  card.platform?.toLowerCase() ?? "",
                );
              const enabled = app === "dsh" && card.inLive === true;
              const dshUnknown = app === "dsh" && card.inLive == null;
              const group = groups.find((item) => item.id === card.groupId);
              const brandIcon =
                card.groupId == null
                  ? undefined
                  : groupBrandIcon(
                      group?.name,
                      group?.subscriptionType,
                      card.provider.name,
                      card.platform,
                    );
              if (simple) {
                // An offline card may omit its platform. The backend only includes
                // imageModel on Codex cards that support image configuration.
                const { groupId, imageModel } = card;
                const hasImageSettings =
                  current &&
                  app === "codex" &&
                  (!prefersDirect || attached) &&
                  groupId != null &&
                  imageModel !== undefined;
                const name = card.provider.name;
                const connection =
                  !routed || !current || interrupted
                    ? undefined
                    : !statusKnown || !!loadError
                      ? "unknown"
                      : directActive
                        ? "direct"
                        : attached &&
                            modeView?.routeProviderId === card.provider.id
                          ? "connected"
                          : "disconnected";
                const activeLabel = enabled
                  ? t("simple.enabled")
                  : !current
                    ? undefined
                    : connection === "direct"
                      ? t("simple.codexConnection.active")
                      : connection === "connected"
                        ? t(
                            modeView?.mode === "stack"
                              ? "simple.stackConnected"
                              : "simple.connected",
                          )
                        : connection === "disconnected"
                          ? t("simple.disconnected")
                          : t("simple.selected");
                return (
                  <HomeGroupRow
                    key={`${card.provider.id}:${hasImageSettings}`}
                    name={card.provider.name}
                    icon={
                      <ProviderIconBox
                        icon={brandIcon ?? card.provider.icon}
                        name={card.provider.name}
                        color={brandIcon ? undefined : card.provider.iconColor}
                        className="h-10 w-10"
                      />
                    }
                    activeLabel={activeLabel}
                    connection={connection}
                    needsVerification={card.verificationPending}
                    busy={busy}
                    onReapply={
                      canReapplyCodex
                        ? () => void operate(card, true)
                        : undefined
                    }
                    onRemove={
                      card.groupId != null && !dshUnknown
                        ? () => confirmRemoval(card)
                        : undefined
                    }
                    status={
                      card.verificationPending
                        ? t("simple.verify")
                        : card.configured
                          ? t("simple.configured")
                          : t("simple.autoConfigure")
                    }
                    modelSettings={
                      hasImageSettings
                        ? {
                            providerId: card.provider.id,
                            groupId,
                            keyId: card.selectedKeyId,
                            model: imageModel,
                            disabled: busy,
                            onChange: (model) =>
                              void changeImageModel(card, model),
                          }
                        : undefined
                    }
                  >
                    {connection === "disconnected" && (
                      <Button
                        variant="outline"
                        size="compact"
                        disabled={busy}
                        onClick={() => void reconnectGroup(card)}
                      >
                        {t("simple.reconnect")}
                      </Button>
                    )}
                    {connection === "unknown" &&
                      (mode.isError || proxy.isError) && (
                        <Button
                          variant="outline"
                          size="compact"
                          disabled={busy || mode.isFetching || proxy.isFetching}
                          onClick={() => void refreshConnection()}
                        >
                          {t("simple.refreshStatus")}
                        </Button>
                      )}
                    {!current && !enabled && (
                      <Button
                        variant="outline"
                        size="compact"
                        disabled={busy}
                        aria-label={t(
                          app === "dsh"
                            ? "simple.enableNamed"
                            : "simple.switchNamed",
                          { name },
                        )}
                        onClick={() => void operate(card, true)}
                      >
                        {t(app === "dsh" ? "simple.enable" : "simple.switch")}
                      </Button>
                    )}
                    {dshUnknown && (
                      <span className="text-caption text-fg-3">
                        {t("simple.unknown")}
                      </span>
                    )}
                  </HomeGroupRow>
                );
              }
              return (
                <ProviderCard
                  key={card.provider.id}
                  provider={{
                    ...card.provider,
                    icon: brandIcon ?? card.provider.icon,
                    iconColor: brandIcon ? undefined : card.provider.iconColor,
                  }}
                  appId={app}
                  fixedService
                  isCurrent={current}
                  presentation={{
                    tone: current || enabled ? "direct" : undefined,
                    status:
                      current || enabled
                        ? {
                            label: enabled
                              ? t("simple.enabled")
                              : t("simple.using"),
                            dot: "direct",
                          }
                        : dshUnknown
                          ? { label: t("simple.unknown"), dot: "muted" }
                          : undefined,
                    buttons: [
                      ...(canReapplyCodex
                        ? [
                            {
                              key: "switch",
                              label: t("simple.reapplyNamed", {
                                name: card.provider.name,
                              }),
                              disabledReason: busy
                                ? t("simple.switchBusy")
                                : undefined,
                              onClick: () =>
                                card.configured
                                  ? void operate(card, true)
                                  : edit(card),
                            },
                          ]
                        : current || enabled
                          ? []
                          : [
                              {
                                key: "switch",
                                label: t(
                                  app === "dsh"
                                    ? "simple.enableNamed"
                                    : "simple.launch",
                                  { name: card.provider.name },
                                ),
                                disabledReason: busy
                                  ? t("simple.switchBusy")
                                  : undefined,
                                onClick: () =>
                                  card.configured
                                    ? void operate(card, true)
                                    : edit(card),
                              },
                            ]),
                      ...(card.groupId != null
                        ? [
                            {
                              key: "remove-group",
                              label: t("simple.removeNamed", {
                                name: card.provider.name,
                              }),
                              disabledReason:
                                busy || dshUnknown
                                  ? t("simple.waitConfig")
                                  : undefined,
                              onClick: () => confirmRemoval(card),
                            },
                          ]
                        : []),
                    ],
                    chips:
                      card.provider.category === "official"
                        ? []
                        : [
                            {
                              key: "key",
                              label: card.verificationPending
                                ? t("simple.verify")
                                : card.configured
                                  ? card.keyMasked || t("simple.configured")
                                  : t("simple.chooseApi"),
                              tone: "outline",
                            },
                          ],
                    editDisabledReason: busy
                      ? t("simple.savingConfig")
                      : undefined,
                  }}
                  onEdit={() => edit(card)}
                  onDelete={() => {}}
                  onConfigureUsage={() => {}}
                  onOpenWebsite={(url) => void settingsApi.openExternal(url)}
                />
              );
            })}
          {data &&
            simple &&
            !data.warning &&
            !data.cards.some((card) => card.groupId != null) && (
              <div className="flex flex-col items-center gap-3 py-10 text-center">
                <Layers className="h-8 w-8 text-fg-3" aria-hidden="true" />
                <p className="font-semibold">{t("simple.noGroups")}</p>
                <p className="text-body text-fg-3">
                  {t("simple.noGroupsHelp")}
                </p>
              </div>
            )}
          {data && !simple && !data.cards.length && (
            <p className="text-body text-fg-3">{t("simple.noServices")}</p>
          )}
          {simple && officialCodex && (
            <div className="mt-3 flex min-h-control-sm items-center justify-end">
              {officialCodex.provider.id === data?.currentProviderId ? (
                <span className="px-3 text-caption text-fg-2" role="status">
                  {t("simple.alreadyOfficial")}
                </span>
              ) : (
                <Button
                  variant="ghost"
                  size="compact"
                  className="text-caption text-fg-2"
                  disabled={busy || isPending || !!loadError}
                  onClick={() => void operate(officialCodex, true)}
                >
                  <Undo2 aria-hidden="true" className="h-3.5 w-3.5" />
                  {t("simple.restoreOfficial")}
                </Button>
              )}
            </div>
          )}
          {!codexHome && feedback}
          {imagegenNote && (
            <details className="text-caption text-fg-3">
              <summary className="cursor-pointer">
                {t("simple.fallback")}
              </summary>
              <p className="mt-1">{imagegenNote}</p>
            </details>
          )}
        </div>
      </main>
      {removing && (
        <Dialog
          open
          onOpenChange={(open) => {
            if (!open && !busy) setRemoving(null);
          }}
        >
          <DialogContent className="w-[calc(100vw-2rem)] max-w-md overflow-y-auto">
            <DialogHeader>
              <DialogTitle
                className="line-clamp-3 [overflow-wrap:anywhere]"
                title={removing.provider.name}
              >
                {t("simple.removeNamed", { name: removing.provider.name })}
              </DialogTitle>
              <DialogDescription>{t("simple.removeHint")}</DialogDescription>
            </DialogHeader>
            {needsReplacement && (
              <label className="grid min-w-0 gap-2 px-6 pb-1 text-body font-medium">
                {t("simple.replacement")}
                <select
                  value={validReplacement ? replacement : ""}
                  disabled={busy || !alternatives.length}
                  onChange={(e) => setReplacement(e.target.value)}
                  className="h-control w-full min-w-0 rounded-control border border-border bg-surface px-3 text-body font-normal focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                >
                  <option value="">{t("simple.chooseReplacement")}</option>
                  {alternatives.map((card) => (
                    <option key={card.provider.id} value={card.provider.id}>
                      {card.provider.name}
                    </option>
                  ))}
                </select>
                {!alternatives.length && (
                  <span>{t("simple.needReplacement")}</span>
                )}
              </label>
            )}
            {error && (
              <p
                role="alert"
                className="break-words px-6 pt-2 text-body text-destructive"
              >
                {error}
              </p>
            )}
            <DialogFooter className="flex-wrap">
              <Button
                variant="outline"
                disabled={busy}
                onClick={() => setRemoving(null)}
              >
                {t("simple.cancel")}
              </Button>
              <Button
                disabled={busy || (needsReplacement && !validReplacement)}
                onClick={() => void removeCard()}
              >
                {needsReplacement
                  ? t("simple.replaceRemove")
                  : t("simple.confirmRemove")}
              </Button>
            </DialogFooter>
          </DialogContent>
        </Dialog>
      )}
      {selectingTool && (
        <Dialog open onOpenChange={setSelectingTool}>
          <DialogContent className="w-[calc(100vw-2rem)] max-w-2xl">
            <DialogHeader>
              <DialogTitle>{t("simple.toolSelector")}</DialogTitle>
              <DialogDescription>{t("simple.toolHint")}</DialogDescription>
            </DialogHeader>
            <div className="grid min-h-0 max-h-[60vh] grid-cols-1 gap-1 overflow-y-auto px-6 pb-1 sm:grid-cols-2">
              {APP_IDS.map((item) => (
                <button
                  key={item}
                  type="button"
                  aria-current={item === app ? "true" : undefined}
                  onClick={() => {
                    setSelectingTool(false);
                    onSelectApp?.(item);
                  }}
                  className="flex items-center gap-3 rounded-control px-3 py-2 text-start text-body transition-colors hover:bg-subtle focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring motion-reduce:transition-none"
                >
                  <AppGlyph app={item} size={20} />
                  <span className="flex-1">{APP_DISPLAY_NAME[item]}</span>
                  {item === app && (
                    <span className="text-caption text-action-text">
                      {t("simple.current")}
                    </span>
                  )}
                </button>
              ))}
            </div>
            <DialogFooter>
              <Button variant="outline" onClick={() => setSelectingTool(false)}>
                {t("simple.cancel")}
              </Button>
            </DialogFooter>
          </DialogContent>
        </Dialog>
      )}
      {adding && (
        <Dialog
          open
          onOpenChange={(open) => {
            if (!open && !busy) setAdding(false);
          }}
        >
          <DialogContent className="w-[calc(100vw-2rem)] overflow-y-auto">
            <DialogHeader>
              <DialogTitle>{t("simple.addGroup")}</DialogTitle>
              <DialogDescription>{t("simple.addHint")}</DialogDescription>
            </DialogHeader>
            <form
              className="space-y-4 px-6 pb-6"
              onSubmit={(e) => {
                e.preventDefault();
                void createCard();
              }}
            >
              <label className="block space-y-2 text-body">
                <span>{t("simple.platformGroup")}</span>
                <select
                  aria-label={t("simple.platformGroup")}
                  className="h-10 w-full rounded-control border border-border bg-surface px-3"
                  value={groupId}
                  onChange={(e) => setGroupId(e.target.value)}
                  disabled={busy || !groups.length}
                >
                  <option value="">{t("simple.chooseGroup")}</option>
                  {groups.map((group) => (
                    <option
                      key={group.id}
                      value={group.id}
                      disabled={groupAdded(group.id)}
                    >
                      {group.name}
                      {groupAdded(group.id) ? t("simple.alreadyAdded") : ""}
                    </option>
                  ))}
                </select>
              </label>
              <Button
                type="button"
                variant="outline"
                disabled={busy || isPending}
                onClick={() => void refetch()}
              >
                {t("simple.refreshGroups")}
              </Button>
              {!availableGroups.length && (
                <p className="text-body text-fg-3">
                  {t("simple.noneAvailable")}
                </p>
              )}
              {error && (
                <p role="alert" className="text-body text-destructive">
                  {error}
                </p>
              )}
              <div className="flex flex-wrap justify-end gap-2">
                <Button
                  type="button"
                  variant="outline"
                  disabled={busy}
                  onClick={() => setAdding(false)}
                >
                  {t("simple.cancel")}
                </Button>
                <Button
                  aria-label={t("simple.confirmAdd")}
                  disabled={
                    busy ||
                    !availableGroups.some(
                      (group) => String(group.id) === groupId,
                    )
                  }
                >
                  {busy ? t("simple.adding") : t("simple.addGroup")}
                </Button>
              </div>
            </form>
          </DialogContent>
        </Dialog>
      )}
      {editing && (
        <Dialog
          open
          onOpenChange={(open) => {
            if (!open && !busy) {
              setEditing(null);
              setKeyId("");
            }
          }}
        >
          <DialogContent className="w-[calc(100vw-2rem)] overflow-y-auto">
            <DialogHeader>
              <DialogTitle className="line-clamp-3 [overflow-wrap:anywhere]">
                {editing.provider.name}
              </DialogTitle>
              <DialogDescription>
                {app === "dsh" ? t("simple.dshKey") : t("simple.keyHint")}
              </DialogDescription>
            </DialogHeader>
            <form
              className="space-y-4 px-6 pb-6"
              onSubmit={(e) => {
                e.preventDefault();
                if (validSelection && !busy)
                  void operate(editing, false, keyId);
              }}
            >
              <label className="block space-y-2 text-body">
                <span>API Key</span>
                <select
                  autoFocus
                  aria-label="API Key"
                  className="h-10 w-full rounded-control border border-border bg-surface px-3"
                  value={validSelection ? keyId : ""}
                  onChange={(e) => setKeyId(e.target.value)}
                  disabled={busy || keyQuery.isPending}
                >
                  <option value="">{t("simple.pickKey")}</option>
                  {keys.map((key) => (
                    <option key={key.id} value={key.id}>
                      {key.name} · {key.keyMasked}
                    </option>
                  ))}
                </select>
              </label>
              {keyQuery.isPending && (
                <p role="status" className="text-body text-fg-3">
                  {t("simple.loadingKeys")}
                </p>
              )}
              {keyQuery.error && (
                <p role="alert" className="text-body text-destructive">
                  {friendlyError(keyQuery.error, t("simple.loadKeysFailed"))}{" "}
                  <Button
                    type="button"
                    variant="outline"
                    onClick={() => void keyQuery.refetch()}
                  >
                    {t("simple.retry")}
                  </Button>
                </p>
              )}
              {!keyQuery.isPending && !keyQuery.error && !keys.length && (
                <p className="text-body text-fg-3">{t("simple.emptyKeys")}</p>
              )}
              {error && (
                <p
                  role="alert"
                  className="break-words text-body text-destructive"
                >
                  {error}
                </p>
              )}
              <div className="flex flex-wrap justify-end gap-2">
                <Button
                  type="button"
                  variant="outline"
                  disabled={busy}
                  onClick={() => {
                    setEditing(null);
                    setKeyId("");
                  }}
                >
                  {t("simple.cancel")}
                </Button>
                <Button variant="outline" disabled={busy || !validSelection}>
                  {t("simple.save")}
                </Button>
                <Button
                  type="button"
                  disabled={busy || !validSelection}
                  onClick={() => void operate(editing, true, keyId)}
                >
                  {busy
                    ? t("simple.working")
                    : app === "dsh"
                      ? t("simple.saveEnable")
                      : t("simple.saveLaunch")}
                </Button>
              </div>
            </form>
          </DialogContent>
        </Dialog>
      )}
      {apply && (
        <ApplyApiDialog
          onClose={() => setApply(false)}
          onCreated={() => {
            void refetch();
            void client.invalidateQueries({ queryKey: ["platform-keys"] });
          }}
        />
      )}
    </>
  );
}
