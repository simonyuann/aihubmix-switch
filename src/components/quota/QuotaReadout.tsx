import { useEffect, useState } from "react";
import { Clock } from "lucide-react";
import { useTranslation } from "react-i18next";
import { cn } from "@/lib/utils";
import type { QuotaLine, QuotaTone } from "./quotaRules";

/** 沿用 v3 的绿 / 橙 / 红：全灰时几档额度看不出差别（用户反馈） */
export const TONE_TEXT: Record<QuotaTone, string> = {
  normal: "text-green-600 dark:text-green-400",
  muted: "text-fg-3",
  warning: "text-orange-500 dark:text-orange-400",
  danger: "text-red-500 dark:text-red-400",
  plain: "",
};

export const TONE_FILL: Record<QuotaTone, string> = {
  normal: "bg-chart-1",
  muted: "bg-chart-1",
  warning: "bg-warning",
  danger: "bg-danger",
  plain: "bg-chart-1",
};

/**
 * 只给数值上色（「5 小时剩余 88%」里的「88%」），档名和「剩余」跟外层的灰字；
 * 句子里没有单独的数值（用完、过期、没查到）时整句上色。className 不传时不上色
 */
export function TonedText({
  text,
  line,
  className = TONE_TEXT[line.tone],
}: {
  text: string;
  line: Pick<QuotaLine, "tone" | "emphasis">;
  className?: string;
}) {
  if (!className) return <>{text}</>;
  const at = line.emphasis ? text.lastIndexOf(line.emphasis) : -1;
  if (at < 0) return <span className={className}>{text}</span>;
  const end = at + line.emphasis!.length;
  return (
    <>
      {text.slice(0, at)}
      <span className={className}>{line.emphasis}</span>
      {text.slice(end)}
    </>
  );
}

/** 每 30 秒刷新一次「x 分钟前」和重置倒计时 */
export function useQuotaClock(active: boolean) {
  const isActive = Boolean(active);
  const [tick, setTick] = useState(() => ({
    active: isActive,
    now: Date.now(),
  }));
  let now = tick.now;
  if (tick.active !== isActive) {
    now = Date.now();
    setTick({ active: isActive, now });
  }
  useEffect(() => {
    if (!isActive) return;
    const timer = setInterval(
      () => setTick({ active: true, now: Date.now() }),
      30_000,
    );
    return () => clearInterval(timer);
  }, [isActive]);
  return isActive ? now : Date.now();
}

/**
 * 额度行后面的「⏱ 2h30m」（卡片、授权中心）：定宽、内容靠左，几行的时钟上下对齐；
 * 这一行没有重置时间时留空占位，免得各行右边缘错开
 */
export function ResetSlot({
  countdown,
  className = "ms-1.5",
}: {
  countdown: string | null;
  className?: string;
}) {
  const { t } = useTranslation();
  return (
    <span
      className={cn(
        "inline-flex w-[var(--w-quota-reset,52px)] shrink-0 items-center gap-0.5 text-fg-3",
        className,
      )}
    >
      {countdown && (
        <>
          <Clock aria-hidden className="h-2.5 w-2.5 shrink-0" strokeWidth={2} />
          <span className="sr-only">
            {t("subscription.resetsIn", { time: countdown })}
          </span>
          <span aria-hidden className="font-mono">
            {countdown}
          </span>
        </>
      )}
    </span>
  );
}
