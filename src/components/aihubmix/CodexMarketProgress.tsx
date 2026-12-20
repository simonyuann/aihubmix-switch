import { useTranslation } from "react-i18next";
import type { CodexMarketProgress as Progress } from "@/lib/codexPluginMarket";

export function CodexMarketProgress({
  progress,
}: {
  progress: Progress | null;
}) {
  const { t } = useTranslation();
  const downloading = progress?.phase === "downloading" && progress.total > 0;
  const percent = downloading
    ? Math.min(
        100,
        Math.max(0, Math.floor((progress.downloaded / progress.total) * 100)),
      )
    : 0;
  const size = (bytes: number) =>
    bytes < 1024 * 1024
      ? `${(bytes / 1024).toFixed(1)} KiB`
      : `${(bytes / 1024 / 1024).toFixed(1)} MiB`;
  const label = !progress
    ? "正在准备插件…"
    : progress.phase === "checking"
      ? "正在校验本地缓存…"
      : progress.phase === "downloading"
        ? !progress.total
          ? `正在下载插件，已下载 ${size(progress.downloaded)}`
          : `正在下载插件 ${size(progress.downloaded)} / ${size(progress.total)}（${percent}%）`
        : progress.phase === "verifying"
          ? "正在校验插件文件…"
          : "正在安装插件…";
  return (
    <div
      role="status"
      aria-live="polite"
      className="space-y-2 rounded-control bg-subtle px-3 py-2 text-caption text-fg-2"
    >
      <p>{label}</p>
      {downloading && (
        <progress
          aria-label={t("simple.pluginDialog.progress")}
          value={progress.downloaded}
          max={progress.total}
          className="h-2 w-full accent-primary"
        />
      )}
    </div>
  );
}
