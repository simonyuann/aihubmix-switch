import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { SettingsRow } from "@/components/settings/SettingsLayout";
import {
  useDesktopProgram,
  type DesktopProgramOptions,
} from "@/hooks/useDesktopProgram";

export function DesktopProgramLocation(props: DesktopProgramOptions) {
  const { t } = useTranslation();
  const { name, executablePath } = props;
  const {
    status,
    checking,
    failed,
    selecting,
    error,
    choose,
    refresh,
    canChoose,
  } = useDesktopProgram(props);
  let label = t(canChoose ? "simple.notFoundChoose" : "simple.notFoundInstall");
  if (status?.installed)
    label = t(executablePath.trim() ? "simple.manual" : "simple.automatic");
  if (failed) label = t("simple.detectionFailed");
  if (checking) label = t("simple.searching");

  return (
    <SettingsRow
      label={t("simple.programPath", { name })}
      description={
        <div aria-live="polite">
          <span
            className={
              !checking && !status?.installed ? "text-danger-text" : ""
            }
          >
            {label}
          </span>
          {status?.installed && status.executablePath && (
            <div className="mt-1 select-text break-all text-fg-2">
              {status.executablePath}
            </div>
          )}
          {!checking && !status?.installed && executablePath && (
            <div className="mt-1 select-text break-all">
              {t("simple.previousPath", { path: executablePath })}
            </div>
          )}
        </div>
      }
      control={
        <>
          {canChoose && (
            <Button
              variant="outline"
              size="compact"
              disabled={selecting}
              onClick={() => void choose()}
            >
              {selecting
                ? t("simple.inspecting")
                : t("simple.chooseNamedProgram", { name })}
            </Button>
          )}
          {executablePath ? (
            <Button
              variant="quiet"
              size="compact"
              disabled={selecting}
              onClick={() => void choose(true)}
            >
              {t("simple.resetAuto")}
            </Button>
          ) : (
            <Button
              variant="quiet"
              size="compact"
              disabled={checking || selecting}
              onClick={refresh}
            >
              {t("simple.detectAgain")}
            </Button>
          )}
        </>
      }
    >
      {error && (
        <p role="alert" className="text-caption text-danger-text">
          {error}
        </p>
      )}
    </SettingsRow>
  );
}
