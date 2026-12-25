import { useCallback, useMemo } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { qoderEdition, type QoderEdition } from "@/config/qoder";
import { providersApi } from "@/lib/api/providers";
import { qoderApi } from "@/lib/api/qoder";
import { resolveManagedAccountId } from "@/lib/authBinding";
import { toast } from "@/lib/toast";
import type { Provider } from "@/types";
import { extractErrorMessage } from "@/utils/errorUtils";
import { useSettingsQuery } from "./settings";

export interface QoderAccountsState {
  status: "loading" | "error" | "ready";
  /** Qoder 现在登着的号 */
  currentAccountId: string | null;
  accountIds: string[];
  /** Qoder 里登着、还没收录的号：切号会覆盖它，先收录 */
  uncollectedLogin: string | null;
  /** 正在添加（切号）的卡 */
  switchingId?: string | null;
}

export const qoderKeys = {
  all: ["qoder"] as const,
  auth: (edition: QoderEdition) => ["qoder", "auth", edition] as const,
  login: (edition: QoderEdition, flowId: string | null) =>
    ["qoder", "login", edition, flowId] as const,
};

// The backend reads the saved edition. Guessing before settings load would
// cache one edition's accounts under the other's key.
export function useQoderEdition(): QoderEdition | undefined {
  const { i18n } = useTranslation();
  const { data: settings, isError } = useSettingsQuery();
  if (!settings && !isError) return undefined;
  return qoderEdition(settings, i18n.language);
}

export const qoderAuthQuery = (edition: QoderEdition) => ({
  queryKey: qoderKeys.auth(edition),
  queryFn: () => qoderApi.getAuthStatus(),
  retry: false,
  staleTime: 30_000,
});

/**
 * 供应商列表里 Qoder 官方账号卡要的东西：授权中心收录的账号、Qoder 现在登着的号（和授权中心
 * 共用同一份查询），以及卡片上的「添加」＝把 Qoder 的登录切到卡片绑定的号。
 */
export function useQoderOfficialCards(enabled: boolean): {
  state: QoderAccountsState;
  switchAccount: (provider: Provider) => void;
} {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const edition = useQoderEdition();
  const status = useQuery({
    ...qoderAuthQuery(edition ?? "global"),
    enabled: enabled && Boolean(edition),
    // Qoder 里 /login 换号也要跟上
    refetchInterval: enabled ? 30_000 : false,
  });

  const mutation = useMutation({
    mutationFn: async (provider: Provider) => {
      const accountId = resolveManagedAccountId(provider.meta, "qoder_oauth");
      if (!accountId) throw new Error(t("qoder.official.accountMissing"));
      return qoderApi.useAccount(accountId);
    },
    onSuccess: (result, provider) => {
      if (edition) queryClient.setQueryData(qoderKeys.auth(edition), result);
      toast.success(t("qoder.official.added", { name: provider.name }), {
        closeButton: true,
      });
    },
    onError: (error) => {
      toast.error(
        t("notifications.addFailed", {
          error: extractErrorMessage(error) || String(error),
        }),
        { closeButton: true },
      );
    },
    onSettled: async () => {
      await queryClient.invalidateQueries({ queryKey: ["providers", "qoder"] });
      await providersApi.updateTrayMenu().catch(() => {});
    },
  });

  const data = status.data;
  const state = useMemo<QoderAccountsState>(
    () => ({
      status: status.isSuccess ? "ready" : status.isError ? "error" : "loading",
      currentAccountId: data?.currentAccountId ?? null,
      accountIds: (data?.accounts ?? []).map((account) => account.id),
      uncollectedLogin: data?.uncollectedLogin ?? null,
      switchingId: mutation.isPending ? mutation.variables?.id : null,
    }),
    [
      status.isSuccess,
      status.isError,
      data,
      mutation.isPending,
      mutation.variables,
    ],
  );
  const { mutate } = mutation;
  const switchAccount = useCallback(
    (provider: Provider) => mutate(provider),
    [mutate],
  );
  return { state, switchAccount };
}
