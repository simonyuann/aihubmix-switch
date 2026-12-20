import { useTranslation } from "react-i18next";
import { useRef, useState } from "react";
import { LogOut } from "lucide-react";
import { useOptionalAccount } from "@/contexts/AccountContext";
import { Button } from "@/components/ui/button";
import { SettingsBlock, SettingsCard, SettingsRow } from "./SettingsLayout";
import { friendlyError } from "@/components/aihubmix/friendlyError";

export function AccountSettings({
  onOpenApiManagement,
  compact = false,
}: {
  compact?: boolean;
  onOpenApiManagement?: () => void;
}) {
  const { t } = useTranslation();
  const account = useOptionalAccount();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const submitting = useRef(false);
  if (!account?.state?.account.loggedIn) return null;

  async function logout() {
    if (!account || submitting.current) return;
    submitting.current = true;
    setBusy(true);
    setError("");
    try {
      await account.logout();
    } catch (e) {
      setError(friendlyError(e, t("simple.logoutFailed")));
    } finally {
      submitting.current = false;
      setBusy(false);
    }
  }

  const manageKeys = onOpenApiManagement && (
    <Button
      variant="outline"
      aria-label={t("simple.manageKeys")}
      disabled={busy}
      onClick={onOpenApiManagement}
    >
      {t(compact ? "simple.manageKeys" : "simple.manage")}
    </Button>
  );
  return (
    <SettingsBlock title={t("simple.account")}>
      <SettingsCard>
        <SettingsRow
          label={t("simple.currentAccount")}
          description={account.state.account.email ?? ""}
          control={
            <>
              {compact && manageKeys}
              <Button
                variant="outline"
                disabled={busy}
                onClick={() => void logout()}
              >
                <LogOut className="h-3.5 w-3.5" />
                {busy ? t("simple.loggingOut") : t("simple.logout")}
              </Button>
            </>
          }
        >
          {error && (
            <p role="alert" className="text-body text-destructive">
              {error}
            </p>
          )}
        </SettingsRow>
        {!compact && manageKeys && (
          <SettingsRow label="API Key" control={manageKeys} />
        )}
      </SettingsCard>
    </SettingsBlock>
  );
}
