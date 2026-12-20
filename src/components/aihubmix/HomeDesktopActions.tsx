import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { FolderOpen, LoaderCircle, Play, RefreshCw } from "lucide-react";
import { Button } from "@/components/ui/button";
import type { useDesktopProgram } from "@/hooks/useDesktopProgram";

interface Props {
  program: ReturnType<typeof useDesktopProgram>;
  name: string;
  busy: boolean;
  busyLabel: string;
  launchLabel: string;
  onLaunch: () => void;
  onClearMessage: () => void;
  children?: ReactNode;
}

export function HomeDesktopActions({
  program,
  name,
  busy,
  busyLabel,
  launchLabel,
  onLaunch,
  onClearMessage,
  children,
}: Props) {
  const { t } = useTranslation();
  const {
    checking,
    failed,
    status,
    error,
    selecting,
    canChoose,
    choose,
    refresh,
  } = program;
  const installed = status?.installed === true;
  const pending = busy || selecting || checking;
  const note = selecting
    ? t("simple.inspecting")
    : checking
      ? t("simple.searching")
      : failed
        ? t("simple.detectionFailed")
        : installed
          ? t("simple.programFound", { name })
          : t("simple.programMissing", { name });
  const Icon = pending
    ? LoaderCircle
    : installed
      ? Play
      : canChoose
        ? FolderOpen
        : RefreshCw;
  const action = busy
    ? busyLabel
    : selecting || checking
      ? t("simple.inspecting")
      : installed
        ? launchLabel
        : t(canChoose ? "simple.chooseProgram" : "simple.detectAgain");
  return (
    <>
      <p
        className="aihub-tool-note text-caption text-fg-2"
        data-found={installed}
        aria-live="polite"
        title={status?.executablePath}
      >
        {note}
      </p>
      <div className="aihub-tool-actions">
        {children}
        <Button
          disabled={pending}
          onClick={() => {
            onClearMessage();
            if (installed) onLaunch();
            else if (canChoose) void choose();
            else refresh();
          }}
        >
          <Icon
            aria-hidden="true"
            className={
              pending
                ? "h-4 w-4 animate-spin motion-reduce:animate-none"
                : "h-4 w-4"
            }
          />
          {action}
        </Button>
      </div>
      {error && (
        <p
          role="alert"
          className="aihub-tool-message text-caption text-danger-text"
        >
          {error}
        </p>
      )}
    </>
  );
}
