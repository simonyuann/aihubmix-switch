import { useTranslation } from "react-i18next";
import { useState } from "react";
import { ChevronRight, RefreshCw, Wallet } from "lucide-react";
import { useOptionalAccount } from "@/contexts/AccountContext";
import { Button } from "@/components/ui/button";
import { HoverTip } from "@/components/ui/hover-tip";
import type { WalletBalance } from "@/lib/api/aihubmix";

function formatBalance(
  wallet: WalletBalance | null | undefined,
  compactCurrency = false,
) {
  const amount =
    wallet?.balance == null
      ? "—"
      : new Intl.NumberFormat("zh-CN", {
          minimumFractionDigits: 2,
          maximumFractionDigits: 2,
        }).format(wallet.balance);
  if (compactCurrency && wallet?.currency === "CNY") return `¥${amount}`;
  return `${wallet?.currency ?? ""} ${amount}`.trim();
}

export function SidebarWalletCard({
  collapsed,
  onRecharge,
}: {
  collapsed: boolean;
  onRecharge?: () => void;
}) {
  const { t } = useTranslation();
  const account = useOptionalAccount();
  const [refreshing, setRefreshing] = useState(false);
  if (!account?.state?.account.loggedIn) return null;

  const amount = account.walletError
    ? t("simple.balanceUnavailable")
    : formatBalance(account.wallet, true);
  if (collapsed) {
    return (
      <HoverTip
        content={[amount, t("simple.recharge")].join(" · ")}
        side="right"
        disableHoverableContent
      >
        <Button
          size="icon"
          variant="quiet"
          className="mx-auto mb-1 h-8 w-12 shrink-0 text-fg-2"
          aria-label={t("simple.topUpLabel", { amount })}
          onClick={onRecharge}
          disabled={!onRecharge}
        >
          <Wallet className="h-5 w-5" aria-hidden="true" />
        </Button>
      </HoverTip>
    );
  }

  return (
    <section
      aria-label={t("simple.accountBalance")}
      className="mx-2 mb-2 grid shrink-0 rounded-panel bg-subtle px-2.5 py-2"
    >
      <div className="flex items-center text-caption text-fg-2">
        <Wallet aria-hidden="true" className="me-1.5 h-3.5 w-3.5" />
        <span>{t("simple.accountBalance")}</span>
        <Button
          type="button"
          variant="quiet"
          size="icon"
          aria-label={t("simple.refreshBalance")}
          title={t("simple.refreshBalance")}
          disabled={refreshing}
          className="h-6 w-6 text-fg-3 hover:bg-selected hover:text-fg-1"
          onClick={async () => {
            setRefreshing(true);
            try {
              await account.refreshWallet();
            } finally {
              setRefreshing(false);
            }
          }}
        >
          <RefreshCw
            aria-hidden="true"
            className={`h-3 w-3 ${refreshing ? "animate-spin motion-reduce:animate-none" : ""}`}
          />
          <span className="sr-only">
            {refreshing ? t("simple.refreshing") : t("simple.refresh")}
          </span>
        </Button>
      </div>
      <div className="flex min-w-0 flex-wrap items-center gap-x-1">
        <strong
          className={`min-w-0 max-w-full truncate font-semibold tabular-nums ${account.walletError ? "text-caption text-fg-2" : "text-[16px] leading-6 tracking-tight text-fg-1"}`}
          title={amount}
          aria-live="polite"
        >
          {amount}
        </strong>
        <Button
          className="-me-1 ms-auto h-7 shrink-0 gap-0.5 px-1 text-caption text-[var(--home-accent)] hover:bg-selected"
          variant="quiet"
          size="compact"
          onClick={onRecharge}
          disabled={!onRecharge}
        >
          {t("simple.recharge")}
          <ChevronRight className="h-3 w-3 rtl:rotate-180" aria-hidden="true" />
        </Button>
      </div>
      {account.walletError && (
        <span role="status" className="sr-only">
          {t("simple.balanceFailed")}
        </span>
      )}
    </section>
  );
}

export function BalanceDisplay() {
  const { t } = useTranslation();
  const account = useOptionalAccount();
  const [refreshing, setRefreshing] = useState(false);
  if (!account?.state?.account.loggedIn) return null;
  return (
    <div
      className="flex items-center"
      style={{ WebkitAppRegion: "no-drag" } as React.CSSProperties}
    >
      <WalletBalanceDisplay
        wallet={account.wallet}
        error={account.walletError}
      />
      <button
        type="button"
        aria-label={t("simple.refreshBalance")}
        title={
          account.walletError
            ? t("simple.balanceRetry")
            : t("simple.refreshBalance")
        }
        disabled={refreshing}
        className="-ms-1 me-2 rounded p-1 text-fg-3 hover:bg-subtle hover:text-fg-1 disabled:opacity-50"
        onClick={async () => {
          setRefreshing(true);
          try {
            await account.refreshWallet();
          } finally {
            setRefreshing(false);
          }
        }}
      >
        <RefreshCw
          aria-hidden="true"
          className={`h-3.5 w-3.5 ${refreshing ? "animate-spin motion-reduce:animate-none" : ""}`}
        />
      </button>
      {account.walletError && (
        <span role="status" className="sr-only">
          {t("simple.balanceFailed")}
        </span>
      )}
    </div>
  );
}

export function WalletBalanceDisplay({
  wallet,
  error,
  compact = false,
}: {
  wallet: WalletBalance | null | undefined;
  error?: string;
  compact?: boolean;
}) {
  const { t } = useTranslation();
  return (
    <div
      className={
        compact
          ? "flex min-w-0 items-center justify-center gap-1 whitespace-nowrap text-[11px] text-muted-foreground"
          : "me-2 flex shrink-0 items-center gap-2 whitespace-nowrap text-body text-fg-3"
      }
      title={error ? t("simple.balanceUnavailable") : undefined}
    >
      {!compact && <Wallet aria-hidden="true" className="h-4 w-4" />}
      <span>
        {error ? t("simple.balanceUnavailable") : t("simple.balance")}
      </span>
      {!error && (
        <span className="tabular-nums text-fg-1">{formatBalance(wallet)}</span>
      )}
    </div>
  );
}
