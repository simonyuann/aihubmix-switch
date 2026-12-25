import { useTranslation } from "react-i18next";
import { useCallback, useEffect, useRef, useState } from "react";
import { friendlyError } from "./friendlyError";
import QRCode from "qrcode";
import { ChevronDown, RefreshCw } from "lucide-react";
import { settingsApi } from "@/lib/api/settings";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogDescription,
  DialogFooter,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger,
} from "@/components/ui/collapsible";
import {
  dispatch,
  type DispatchArgs,
  type RechargeOrder,
  type RechargeOverview,
} from "@/lib/api/aihubmix";
const pending = (order: RechargeOrder) =>
  ["PENDING", "PAID", "RECHARGING"].includes(order.status);
function orderDate(value: string) {
  const date = new Date(value);
  return Number.isNaN(date.getTime())
    ? "充值订单"
    : new Intl.DateTimeFormat("zh-CN", {
        dateStyle: "short",
        timeStyle: "short",
      }).format(date);
}
export function validAmount(amount: string, minimum: number, maximum: number) {
  return (
    /^\d{1,9}(\.\d{0,2})?$/.test(amount) &&
    Number(amount) >= minimum &&
    Number(amount) <= maximum
  );
}
export type PaymentLinks = Map<
  number,
  Pick<RechargeOrder, "qrCode" | "payUrl">
>;

export function RechargeDialog({
  open,
  onClose,
  onPaid,
  paymentLinks,
}: {
  open: boolean;
  onClose: () => void;
  onPaid: () => void;
  paymentLinks?: PaymentLinks;
}) {
  const { t } = useTranslation();
  const orderStatus: Record<string, string> = {
    PENDING: t("simple.wallet.PENDING"),
    PAID: t("simple.wallet.PAID"),
    RECHARGING: t("simple.wallet.RECHARGING"),
    COMPLETED: t("simple.wallet.COMPLETED"),
    CANCELLED: t("simple.wallet.CANCELLED"),
    EXPIRED: t("simple.wallet.EXPIRED"),
    FAILED: t("simple.wallet.FAILED"),
  };

  const [overview, setOverview] = useState<RechargeOverview | null>(null),
    [amount, setAmount] = useState("20"),
    [method, setMethod] = useState(""),
    [order, setOrder] = useState<RechargeOrder | null>(null),
    [qr, setQr] = useState(""),
    [error, setError] = useState(""),
    [busy, setBusy] = useState(false),
    [loading, setLoading] = useState(false),
    [overviewFailed, setOverviewFailed] = useState(false),
    [uncertain, setUncertain] = useState(false),
    [historyOpen, setHistoryOpen] = useState(false),
    [now, setNow] = useState(Date.now());
  const bodyRef = useRef<HTMLDivElement>(null);
  const mounted = useRef(true),
    gate = useRef(false),
    revision = useRef(0),
    paid = useRef(new Set<number>()),
    paidCallback = useRef(onPaid);
  const localLinks = useRef<PaymentLinks>(new Map());
  const linksForAccount = paymentLinks ?? localLinks.current;
  const preservePaymentLinks = useCallback(
    (next: RechargeOrder): RechargeOrder => {
      if (next.status !== "PENDING") {
        linksForAccount.delete(next.id);
        return { ...next, qrCode: undefined, payUrl: undefined };
      }
      const previous = linksForAccount.get(next.id);
      const links = {
        qrCode: next.qrCode || previous?.qrCode,
        payUrl: next.payUrl || previous?.payUrl,
      };
      if (links.qrCode || links.payUrl) linksForAccount.set(next.id, links);
      return { ...next, ...links };
    },
    [linksForAccount],
  );
  paidCallback.current = onPaid;
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      revision.current++;
    };
  }, []);
  const refresh = useCallback(async () => {
    setLoading(true);
    try {
      const next = await dispatch("payment-overview");
      if (!mounted.current) return;
      setOverview({ ...next, orders: next.orders.map(preservePaymentLinks) });
      setMethod((current) =>
        next.methods.some((m) => m.id === current)
          ? current
          : (next.methods[0]?.id ?? ""),
      );
      setUncertain(false);
      setOverviewFailed(false);
      setError("");
    } catch (e) {
      if (mounted.current) {
        setError(friendlyError(e, "加载充值信息失败，请重试。"));
        setOverviewFailed(true);
        setOverview((current) =>
          current ? { ...current, balance: null } : null,
        );
      }
    } finally {
      if (mounted.current) setLoading(false);
    }
  }, [preservePaymentLinks]);
  useEffect(() => {
    if (open) void refresh();
  }, [open, refresh]);
  useEffect(() => {
    if (bodyRef.current) bodyRef.current.scrollTop = 0;
  }, [order?.id]);
  const apply = useCallback(
    (next: RechargeOrder) => {
      if (!mounted.current) return;
      next = preservePaymentLinks(next);
      setOrder(next);
      setOverview((current) =>
        current
          ? {
              ...current,
              orders: [next, ...current.orders.filter((o) => o.id !== next.id)],
              balance: next.status === "COMPLETED" ? null : current.balance,
            }
          : current,
      );
      if (next.status === "COMPLETED" && !paid.current.has(next.id)) {
        paid.current.add(next.id);
        void refresh();
        paidCallback.current();
      }
    },
    [refresh, preservePaymentLinks],
  );
  useEffect(() => {
    if (!open || !order || !pending(order)) return;
    let stopped = false,
      polling = false;
    const poll = async () => {
      if (gate.current || polling) return;
      polling = true;
      const rev = revision.current;
      try {
        const next = await dispatch("payment-order", {
          id: order.id,
        });
        if (!stopped && mounted.current && rev === revision.current)
          apply(next);
      } catch (e) {
        if (!stopped && mounted.current)
          setError(friendlyError(e, "刷新充值状态失败，请重试。"));
      } finally {
        polling = false;
      }
    };
    void poll();
    const timer = setInterval(() => void poll(), 5000);
    const clock = setInterval(() => setNow(Date.now()), 1000);
    return () => {
      stopped = true;
      clearInterval(timer);
      clearInterval(clock);
    };
  }, [open, order?.id, order?.status, apply]);
  useEffect(() => {
    let active = true;
    setQr("");
    const content = order?.qrCode || order?.payUrl;
    if (content && order?.status === "PENDING")
      void QRCode.toDataURL(content, {
        width: 260,
        margin: 2,
        errorCorrectionLevel: "M",
      })
        .then((value) => {
          if (active) setQr(value);
        })
        .catch(() => {
          if (active) setError("付款码生成失败，请打开支付页面。");
        });
    return () => {
      active = false;
    };
  }, [order?.id, order?.status, order?.qrCode, order?.payUrl]);
  async function operate(
    ...args: DispatchArgs<
      "payment-create" | "payment-order" | "payment-verify" | "payment-cancel"
    >
  ) {
    if (gate.current) return;
    const creation = args[0] === "payment-create";
    gate.current = true;
    revision.current++;
    setBusy(true);
    setError("");
    try {
      const next = await dispatch(...args);
      if (mounted.current) {
        apply(next);
        if (next.checkoutWarning) setError(next.checkoutWarning);
        if (creation) {
          setUncertain(false);
          setHistoryOpen(false);
        }
      }
    } catch (e) {
      if (mounted.current) {
        setError(friendlyError(e, "充值操作未能确认，请刷新充值记录。"));
        if (creation) setUncertain(true);
      }
    } finally {
      gate.current = false;
      if (mounted.current) setBusy(false);
    }
  }
  const selected = overview?.methods.find((m) => m.id === method);
  const minimum = Math.max(
    0.01,
    overview?.minAmount ?? 0,
    selected?.minAmount ?? 0,
  );
  const maximum = Math.min(
    ...[overview?.maxAmount, selected?.maxAmount].filter(
      (v): v is number => !!v && v > 0,
    ),
  );
  const outstanding =
    overview?.orders.find(pending) ?? (order && pending(order) ? order : null);
  const blockReason = loading
    ? "正在刷新充值信息，请稍候。"
    : overviewFailed || !overview
      ? "充值信息暂不可用，请刷新后重试。"
      : !overview.enabled
        ? "当前充值服务不可用，请稍后重试。"
        : uncertain
          ? "请先刷新充值记录，确认上次提交结果。"
          : outstanding
            ? outstanding.status === "PENDING"
              ? "已有待付款订单，请先继续支付或取消。"
              : "已有充值正在处理，请查看订单状态。"
            : !selected
              ? "暂无可用支付方式，请稍后重试。"
              : !validAmount(amount, minimum, maximum)
                ? `请输入 ${minimum}–${Number.isFinite(maximum) ? maximum : "不限"} 范围内的金额，最多保留两位小数。`
                : busy
                  ? "正在处理，请稍候。"
                  : "";
  const remaining = order
    ? Math.max(0, Math.ceil((Date.parse(order.expiresAt) - now) / 1000))
    : 0;
  return (
    <Dialog
      open={open}
      onOpenChange={(value) => {
        if (!value && !busy) onClose();
      }}
    >
      <DialogContent className="max-h-[calc(100dvh-2rem)] w-[calc(100vw-2rem)] overflow-hidden">
        <DialogHeader>
          <DialogTitle>{t("simple.wallet.title")}</DialogTitle>
          <DialogDescription>{t("simple.wallet.hint")}</DialogDescription>
        </DialogHeader>
        <div
          ref={bodyRef}
          className="min-h-0 space-y-3 overflow-y-auto px-6 pb-1 text-body [&_label]:block [&_label]:space-y-2"
        >
          <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1">
            <p className="min-w-0 break-all text-fg-3">{overview?.email}</p>
            <div className="flex shrink-0 items-center gap-1">
              <p className="tabular-nums">
                {t("simple.wallet.balance", {
                  balance: `${overview?.currency ?? ""} ${overview?.balance?.toFixed(2) ?? "—"}`,
                })}
              </p>
              <Button
                variant="ghost"
                size="icon-compact"
                aria-label={t("simple.wallet.refresh")}
                title={t("simple.wallet.refresh")}
                disabled={busy || loading}
                onClick={() => void refresh()}
              >
                <RefreshCw
                  aria-hidden="true"
                  className={`h-3.5 w-3.5 ${loading ? "animate-spin motion-reduce:animate-none" : ""}`}
                />
              </Button>
            </div>
          </div>
          {error && (
            <p role="alert" className="break-words text-destructive">
              {error}
            </p>
          )}
          {uncertain && <p role="alert">{t("simple.wallet.uncertain")}</p>}
          {!order && (
            <div className="space-y-3 rounded-panel border border-border p-4">
              <label>
                {t("simple.wallet.amount")}
                <Input
                  value={amount}
                  inputMode="decimal"
                  onChange={(e) => setAmount(e.target.value)}
                  disabled={busy}
                />
              </label>
              <div
                className="flex flex-wrap gap-2"
                aria-label={t("simple.wallet.presets")}
              >
                {[20, 50, 100].map((value) => (
                  <Button
                    key={value}
                    type="button"
                    variant={Number(amount) === value ? "solid" : "outline"}
                    size="compact"
                    disabled={busy || value < minimum || value > maximum}
                    onClick={() => setAmount(String(value))}
                  >
                    {t("simple.wallet.yuan", { amount: value })}
                  </Button>
                ))}
              </div>
              <p className="text-fg-3">
                {t("simple.wallet.limits", {
                  min: minimum,
                  max: Number.isFinite(maximum)
                    ? maximum
                    : t("simple.wallet.unlimited"),
                  fee: selected?.feeRate ?? 0,
                })}
              </p>
              <label>
                {t("simple.wallet.method")}
                <select
                  className="w-full rounded-control border border-border bg-surface p-2"
                  value={method}
                  onChange={(e) => setMethod(e.target.value)}
                >
                  {overview?.methods.map((m) => (
                    <option key={m.id} value={m.id}>
                      {m.name}
                    </option>
                  ))}
                </select>
              </label>
              <Button
                className="w-full"
                disabled={!!blockReason}
                onClick={() =>
                  void operate("payment-create", { amount, method })
                }
              >
                {t("simple.wallet.create")}
              </Button>
              {blockReason && (
                <p role="status" className="text-caption text-fg-2">
                  {blockReason}
                </p>
              )}
              {outstanding && (
                <Button
                  variant="outline"
                  disabled={busy || loading}
                  onClick={() =>
                    void operate("payment-order", { id: outstanding.id })
                  }
                >
                  {t("simple.wallet.pending")}
                </Button>
              )}
            </div>
          )}
          {order && (
            <section className="space-y-3 rounded-panel border border-border p-3">
              <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1">
                <p className="font-semibold">{t("simple.wallet.order")}</p>
                <p className="text-fg-3">
                  {orderStatus[order.status] ?? order.status}
                </p>
              </div>
              <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1">
                <p className="tabular-nums">
                  {t("simple.wallet.payAmount", {
                    amount: `${order.currency} ${order.payAmount ?? "—"}`,
                  })}
                </p>
                {order.status === "PENDING" && (
                  <p className="text-fg-3 tabular-nums">
                    {t("simple.wallet.remaining", { seconds: remaining })}
                  </p>
                )}
              </div>
              {qr && order.status === "PENDING" && remaining > 0 && (
                <img
                  src={qr}
                  alt={t("simple.wallet.qr")}
                  width={260}
                  height={260}
                  className="mx-auto aspect-square h-auto w-[clamp(9rem,32dvh,14rem)] max-w-full rounded-control bg-white object-contain"
                />
              )}
              {order.status === "PENDING" &&
                remaining > 0 &&
                !qr &&
                !order.payUrl && (
                  <p className="text-fg-3">{t("simple.wallet.noPayment")}</p>
                )}
              <div className="flex flex-wrap justify-center gap-2">
                {order.payUrl &&
                  order.status === "PENDING" &&
                  remaining > 0 && (
                    <Button
                      variant="outline"
                      size="compact"
                      onClick={() =>
                        void settingsApi
                          .openExternal(order.payUrl!)
                          .catch((e) =>
                            setError(
                              friendlyError(
                                e,
                                "操作失败，请刷新充值记录后重试。",
                              ),
                            ),
                          )
                      }
                    >
                      {t("simple.wallet.open")}
                    </Button>
                  )}
                {order.status === "PENDING" && (
                  <Button
                    size="compact"
                    disabled={busy}
                    onClick={() =>
                      void operate("payment-verify", { id: order.id })
                    }
                  >
                    {t("simple.wallet.verify")}
                  </Button>
                )}
                {(order.status === "PAID" || order.status === "RECHARGING") && (
                  <Button
                    size="compact"
                    disabled={busy}
                    onClick={() =>
                      void operate("payment-order", { id: order.id })
                    }
                  >
                    {t("simple.wallet.status")}
                  </Button>
                )}
                {order.status === "PENDING" && (
                  <Button
                    variant="outline"
                    size="compact"
                    disabled={busy}
                    onClick={() =>
                      void operate("payment-cancel", { id: order.id })
                    }
                  >
                    {t("simple.wallet.cancel")}
                  </Button>
                )}
                {!pending(order) && (
                  <Button disabled={busy} onClick={() => setOrder(null)}>
                    {t("simple.wallet.back")}
                  </Button>
                )}
              </div>
            </section>
          )}
          <Collapsible open={historyOpen} onOpenChange={setHistoryOpen}>
            <CollapsibleTrigger asChild>
              <button className="flex w-full items-center justify-between gap-2 rounded-control py-2 text-start text-fg-2 hover:text-fg-1 focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring">
                <span>
                  {t("simple.wallet.history")}
                  {overview && (
                    <span className="ms-2 text-fg-3">
                      {overview.orders.length}
                    </span>
                  )}
                </span>
                <ChevronDown
                  aria-hidden="true"
                  className={`h-4 w-4 transition-transform ${historyOpen ? "rotate-180" : ""}`}
                />
              </button>
            </CollapsibleTrigger>
            <CollapsibleContent className="space-y-2 pb-2 pt-1">
              {overview?.orders.map((o) => (
                <button
                  key={o.id}
                  className="flex w-full justify-between gap-2 rounded-control border border-border p-2 text-start hover:bg-subtle"
                  onClick={() => void operate("payment-order", { id: o.id })}
                  disabled={busy}
                >
                  <span>
                    {orderDate(o.createdAt)} ·{" "}
                    {o.method === "wxpay"
                      ? t("simple.wallet.wechat")
                      : o.method === "alipay"
                        ? t("simple.wallet.alipay")
                        : t("simple.recharge")}{" "}
                    · {o.currency} {o.amount ?? "—"}
                  </span>
                  <span>{orderStatus[o.status] ?? o.status}</span>
                </button>
              ))}
              {overview && !overview.orders.length && (
                <p className="text-fg-3">{t("simple.wallet.empty")}</p>
              )}
            </CollapsibleContent>
          </Collapsible>
        </div>
        <DialogFooter>
          <Button variant="outline" disabled={busy} onClick={onClose}>
            {t("simple.wallet.close")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
