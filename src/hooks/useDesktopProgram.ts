import { useCallback, useEffect, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import { isMac, isWindows } from "@/lib/platform";
import { codexDesktop, setCodexDesktopPreferences } from "@/lib/codexDesktop";

export interface ProgramStatus {
  installed: boolean;
  executablePath?: string;
  platform?: string;
}

export interface DesktopProgramOptions {
  name: string;
  executablePath: string;
  inspect: (path: string) => Promise<ProgramStatus>;
  onChange: (path: string) => void | Promise<void>;
  canChoose?: boolean;
}

// Selecting Codex also refreshes its model catalog. Commit the preference only
// after the native picker has validated both the installation and the catalog.
export async function saveCodexProgram(executablePath: string, t: TFunction) {
  const context = await codexDesktop.selectInstallation(executablePath);
  if (!setCodexDesktopPreferences({ executablePath }))
    throw t("simple.saveFailed");
  if (context?.storeActivation) return t("simple.storeSelected");
  const windowInfo =
    context?.model && context.contextWindow
      ? t("simple.contextWindow", {
          model: context.model,
          size: (context.contextWindow / 1000).toLocaleString(),
        })
      : "";
  return t("simple.programUpdated", { windowInfo });
}

export function useDesktopProgram({
  name,
  executablePath,
  inspect,
  onChange,
  canChoose = true,
}: DesktopProgramOptions) {
  const { t } = useTranslation();
  const [status, setStatus] = useState<ProgramStatus | null>(null);
  const [checking, setChecking] = useState(true);
  const [failed, setFailed] = useState(false);
  const [selecting, setSelecting] = useState(false);
  const [error, setError] = useState("");
  const [revision, setRevision] = useState(0);
  const refresh = useCallback(() => {
    setError("");
    setRevision((value) => value + 1);
  }, []);

  useEffect(() => {
    let current = true;
    setChecking(true);
    setStatus(null);
    setFailed(false);
    void (async () => {
      try {
        const result = await inspect(executablePath);
        if (current) setStatus(result);
      } catch {
        if (current) setFailed(true);
      } finally {
        if (current) setChecking(false);
      }
    })();
    return () => {
      current = false;
    };
  }, [executablePath, inspect, revision]);

  async function choose(reset = false) {
    if (selecting || (!canChoose && !reset)) return;
    setSelecting(true);
    setError("");
    try {
      const path = reset
        ? ""
        : await open({
            multiple: false,
            directory: false,
            ...(isWindows() || isMac()
              ? {
                  filters: [
                    {
                      name: t("simple.programFile", { name }),
                      extensions: [isWindows() ? "exe" : "app"],
                    },
                  ],
                }
              : {}),
          });
      if (typeof path !== "string") return;
      if (!reset && !(await inspect(path)).installed) {
        setError(t("simple.invalidProgram", { name }));
        return;
      }
      await onChange(path);
      // A repaired installation can have exactly the same path as before.
      if (path === executablePath) refresh();
    } catch {
      setError(t("simple.inspectFailed", { name }));
    } finally {
      setSelecting(false);
    }
  }

  return {
    status,
    checking,
    failed,
    selecting,
    error,
    choose,
    refresh,
    canChoose,
  };
}
