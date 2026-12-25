import { useTranslation } from "react-i18next";
import { useEffect, useRef, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { ArrowLeft, ArrowRight, Check, Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { useAccount } from "@/contexts/AccountContext";
import { dispatch, type LogoutResult } from "@/lib/api/aihubmix";
import {
  DRAG_REGION_ATTR,
  DRAG_REGION_STYLE,
  isLinux,
  isWindows,
} from "@/lib/platform";
import { WindowControls } from "@/components/shell/WindowControls";
import { useSettingsQuery } from "@/lib/query";
import logo from "@/assets/icons/aihubmix-a.png";
import { friendlyError } from "./friendlyError";

type Mode = "login" | "register" | "forgot";
// Tauri rejects login with the exact strings from service.rs::network_stage.
// A 401 may also mention the proxy, but is not a transport error.
const loginNetworkErrors = new Set([
  "域名解析失败",
  "TLS 安全连接失败",
  "无法建立连接（网络或代理）",
  "连接平台超时",
  "等待平台响应超时",
  "读取平台响应失败",
]);

interface AuthSettings {
  registrationEnabled: boolean;
  emailVerifyEnabled: boolean;
  passwordResetEnabled: boolean;
  invitationCodeEnabled: boolean;
  captchaRequired: boolean;
  agreements?: { title: string; content: string }[];
}
export function LoginPage() {
  const { t } = useTranslation();
  const session = useAccount();
  const client = useQueryClient();
  const { data: windowSettings, isError: settingsError } = useSettingsQuery();
  const windowControls =
    isWindows() || (isLinux() && windowSettings?.useAppWindowControls);
  const [mode, setMode] = useState<Mode>("login");
  const [settings, setSettings] = useState<AuthSettings | null>(null);
  const [settingsAttempt, setSettingsAttempt] = useState(0);
  const [settingsLoading, setSettingsLoading] = useState(true);
  const [loginNetworkFailed, setLoginNetworkFailed] = useState(false);
  const connectionFailed = !settings && !settingsLoading;
  const canChangeProxy = connectionFailed || loginNetworkFailed;
  const [changingProxy, setChangingProxy] = useState(false);
  const proxyCheck = useQuery({
    queryKey: ["auth-proxy-enabled", settingsAttempt],
    queryFn: () => dispatch<boolean>("auth-proxy-enabled"),
    enabled: canChangeProxy,
    networkMode: "always",
    retry: false,
    gcTime: 0,
  });
  const manualProxy =
    proxyCheck.isSuccess && !proxyCheck.isFetching
      ? proxyCheck.data
      : undefined;
  const proxyAction =
    manualProxy === true
      ? t("simple.auth.clearProxy")
      : manualProxy === false && windowSettings && !settingsError
        ? windowSettings.aihubFollowSystemProxy
          ? t("simple.auth.useDirect")
          : t("simple.auth.useSystemProxy")
        : null;
  const settingsRequest = useRef<{
    attempt: number;
    request: Promise<AuthSettings>;
  } | null>(null);
  const [email, setEmail] = useState("");
  const [password, setPassword] = useState("");
  const [confirm, setConfirm] = useState("");
  const [code, setCode] = useState("");
  const [invitation, setInvitation] = useState("");
  const [busy, setBusy] = useState(false);
  const [sending, setSending] = useState(false);
  const [cooldown, setCooldown] = useState(0);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [accepted, setAccepted] = useState(false);
  const agreements = settings?.agreements ?? [];
  const needsAgreement = mode === "register" && agreements.length > 0;
  const [remember, setRemember] = useState(false);
  const [savedEmail, setSavedEmail] = useState("");
  const [forgetting, setForgetting] = useState(false);
  const formEdited = useRef(false);
  const savedPasswordAvailable =
    mode === "login" && remember && !!savedEmail && savedEmail === email.trim();
  useEffect(() => {
    let current = true;
    void dispatch<string | null>("remembered-login")
      .then((saved) => {
        if (current && typeof saved === "string" && saved) {
          setSavedEmail(saved);
          if (!formEdited.current) {
            setEmail(saved);
            setRemember(true);
          }
        }
      })
      .catch(() => {});
    return () => {
      current = false;
    };
  }, []);
  async function changeRemember(checked: boolean) {
    formEdited.current = true;
    if (!checked && savedEmail) {
      setForgetting(true);
      try {
        await dispatch("forget-remembered-login");
        setSavedEmail("");
      } catch {
        setError("未能清除保存的密码，请重试。");
        return;
      } finally {
        setForgetting(false);
      }
    }
    setRemember(checked);
  }
  const gate = useRef(false);
  const active = useRef(true);
  useEffect(() => {
    active.current = true;
    let current = true;
    setSettings(null);
    setAccepted(false);
    setError("");
    if (settingsRequest.current?.attempt !== settingsAttempt) {
      settingsRequest.current = {
        attempt: settingsAttempt,
        request: dispatch<AuthSettings>("auth-settings"),
      };
    }
    settingsRequest.current.request
      .then((value) => {
        if (current) setSettings(value);
      })
      .catch((e) => {
        if (current) setError(friendlyError(e, ""));
      })
      .finally(() => {
        if (current) setSettingsLoading(false);
      });
    return () => {
      current = false;
      active.current = false;
    };
  }, [settingsAttempt]);
  useEffect(() => {
    if (cooldown <= 0) return;
    const timer = window.setTimeout(
      () => setCooldown((value) => value - 1),
      1000,
    );
    return () => clearTimeout(timer);
  }, [cooldown]);
  function retrySettings() {
    setLoginNetworkFailed(false);
    setSettingsLoading(true);
    setSettingsAttempt((value) => value + 1);
  }

  async function changeProxyAndRetry() {
    if (gate.current || !canChangeProxy || !proxyAction) return;
    gate.current = true;
    setChangingProxy(true);
    try {
      if (manualProxy) {
        await dispatch("auth-reset-proxy");
        await Promise.all([
          client.invalidateQueries({ queryKey: ["globalProxyUrl"] }),
          client.invalidateQueries({ queryKey: ["upstreamProxyStatus"] }),
        ]);
      } else {
        await dispatch("auth-set-follow-system", {
          enabled: !windowSettings?.aihubFollowSystemProxy,
        });
      }
      await client.invalidateQueries({ queryKey: ["settings"] });
      // Retry only the public settings read. Authentication stays user-initiated.
      if (active.current) retrySettings();
    } catch {
      if (active.current) setError(t("simple.auth.proxyChangeFailed"));
    } finally {
      gate.current = false;
      if (active.current) setChangingProxy(false);
    }
  }

  function changeMode(next: Mode) {
    formEdited.current = true;
    setMode(next);
    setLoginNetworkFailed(false);
    setError("");
    setNotice("");
    setPassword("");
    setConfirm("");
    setCode("");
  }
  async function sendCode() {
    if (gate.current || cooldown || !email.trim()) return;
    gate.current = true;
    setSending(true);
    setError("");
    setNotice("");
    try {
      await dispatch("send-code", { email: email.trim() });
      if (active.current) {
        setNotice(t("simple.auth.sent"));
        setCooldown(60);
      }
    } catch (e) {
      if (active.current)
        setError(friendlyError(e, "验证码发送失败，请稍后重试。"));
    } finally {
      gate.current = false;
      if (active.current) setSending(false);
    }
  }
  async function submit() {
    if (
      gate.current ||
      forgetting ||
      settingsLoading ||
      !settings ||
      settings.captchaRequired ||
      (mode === "register" && !settings.registrationEnabled) ||
      (mode === "forgot" && !settings.passwordResetEnabled) ||
      (needsAgreement && !accepted)
    )
      return;
    setLoginNetworkFailed(false);
    setError("");
    setNotice("");
    if (mode === "register" && password !== confirm) {
      setError(t("simple.auth.mismatch"));
      return;
    }
    gate.current = true;
    setBusy(true);
    try {
      if (mode === "forgot") {
        await dispatch("forgot-password", { email: email.trim() });
        if (active.current)
          setNotice(
            "若该邮箱已注册，你会收到密码重置邮件。请通过邮件中的链接设置新密码，再返回登录。",
          );
      } else {
        await session.authenticate(mode, {
          email: email.trim(),
          password,
          ...(mode === "login" && remember
            ? {
                remember: true,
                useSavedPassword: savedPasswordAvailable && !password,
              }
            : {}),
          emailCode: code.trim(),
          invitationCode: invitation.trim(),
        });
      }
    } catch (e) {
      if (active.current) {
        if (
          mode === "login" &&
          typeof e === "string" &&
          loginNetworkErrors.has(e)
        )
          setLoginNetworkFailed(true);
        const message = friendlyError(
          e,
          mode === "register"
            ? "注册失败，请稍后重试。"
            : "操作失败，请检查网络后重试。",
        );
        if (message === "请重新输入密码") setSavedEmail("");
        setError(message);
      }
    } finally {
      gate.current = false;
      if (active.current) setBusy(false);
    }
  }
  async function clearPreviousAccount() {
    if (gate.current) return;
    gate.current = true;
    setBusy(true);
    try {
      const result = await dispatch<LogoutResult>("logout");
      setError("");
      setNotice(
        result?.logoutNotice ||
          result?.revocationWarning ||
          "已退出本机旧账号，请重新登录。",
      );
    } catch (e) {
      setError(friendlyError(e, "退出账号失败，请重试。"));
    } finally {
      gate.current = false;
      setBusy(false);
    }
  }
  const displayedError =
    error ||
    (connectionFailed ? t("simple.auth.connectionFailed") : session.error);
  const title =
    mode === "login"
      ? t("simple.auth.loginTitle")
      : mode === "register"
        ? t("simple.auth.registerTitle")
        : t("simple.auth.resetTitle");
  return (
    <div className="flex h-screen flex-col overflow-hidden bg-app text-fg-1">
      <div className="flex h-12 shrink-0 items-center">
        <div
          className="h-full flex-1"
          {...DRAG_REGION_ATTR}
          style={DRAG_REGION_STYLE as React.CSSProperties}
        />
        {windowControls && (
          <div className="flex gap-1 px-3">
            <WindowControls />
          </div>
        )}
      </div>
      <main className="flex min-h-0 flex-1 flex-col items-center overflow-y-auto px-6 py-10">
        <div className="aihub-page-enter my-auto w-full max-w-[400px] shrink-0">
          <div className="mb-10 flex items-center justify-center gap-3">
            <img src={logo} alt="" className="h-10 w-10 rounded-xl" />
            <span className="text-xl font-semibold tracking-tight">
              AIHub Switch
            </span>
          </div>
          {mode !== "login" && (
            <Button
              variant="ghost"
              className="-ms-3 mb-5"
              onClick={() => changeMode("login")}
              disabled={busy || sending}
            >
              <ArrowLeft className="me-2 h-4 w-4" />
              {t("simple.auth.back")}
            </Button>
          )}
          <h2 className="text-page font-semibold">{title}</h2>
          <p className="mb-7 mt-2 text-body text-fg-3">
            {mode === "login"
              ? t("simple.auth.loginHint")
              : mode === "register"
                ? t("simple.auth.registerHint")
                : t("simple.auth.resetHint")}
          </p>
          {settings?.captchaRequired ? (
            <div className="space-y-4">
              <p className="text-body text-fg-2">
                {t("simple.auth.challenge")}
              </p>
            </div>
          ) : (
            <form
              className="space-y-4"
              onSubmit={(e) => {
                e.preventDefault();
                void submit();
              }}
            >
              <label className="block space-y-2 text-body">
                <span>{t("simple.auth.email")}</span>
                <Input
                  aria-label={t("simple.auth.email")}
                  type="email"
                  autoComplete="username"
                  placeholder="you@example.com"
                  value={email}
                  onChange={(e) => {
                    formEdited.current = true;
                    setEmail(e.target.value);
                    setCode("");
                  }}
                  required
                  disabled={busy || sending}
                />
              </label>
              {mode !== "forgot" && (
                <label className="block space-y-2 text-body">
                  <span>{t("simple.auth.password")}</span>
                  <Input
                    aria-label={t("simple.auth.password")}
                    type="password"
                    autoComplete={
                      mode === "register" ? "new-password" : "current-password"
                    }
                    minLength={mode === "register" ? 8 : undefined}
                    value={password}
                    onChange={(e) => {
                      formEdited.current = true;
                      setPassword(e.target.value);
                    }}
                    placeholder={
                      savedPasswordAvailable
                        ? t("simple.auth.saved")
                        : undefined
                    }
                    required={!savedPasswordAvailable}
                    disabled={busy}
                  />
                </label>
              )}
              {mode === "register" && (
                <>
                  <label className="block space-y-2 text-body">
                    <span>{t("simple.auth.confirm")}</span>
                    <Input
                      aria-label={t("simple.auth.confirm")}
                      type="password"
                      autoComplete="new-password"
                      minLength={8}
                      value={confirm}
                      onChange={(e) => setConfirm(e.target.value)}
                      required
                      disabled={busy}
                    />
                  </label>
                  {settings?.emailVerifyEnabled && (
                    <label className="block space-y-2 text-body">
                      <span>{t("simple.auth.emailCode")}</span>
                      <div className="flex gap-2">
                        <Input
                          aria-label={t("simple.auth.emailCode")}
                          autoComplete="one-time-code"
                          value={code}
                          onChange={(e) => setCode(e.target.value)}
                          required
                          disabled={busy}
                        />
                        <Button
                          type="button"
                          variant="outline"
                          onClick={() => void sendCode()}
                          disabled={
                            busy || sending || cooldown > 0 || !email.trim()
                          }
                        >
                          {cooldown > 0
                            ? t("simple.auth.seconds", { seconds: cooldown })
                            : sending
                              ? t("simple.auth.sending")
                              : t("simple.auth.sendCode")}
                        </Button>
                      </div>
                    </label>
                  )}
                  {settings?.invitationCodeEnabled && (
                    <Input
                      aria-label={t("simple.auth.invite")}
                      placeholder={t("simple.auth.invite")}
                      required
                      value={invitation}
                      onChange={(e) => setInvitation(e.target.value)}
                      disabled={busy}
                    />
                  )}
                </>
              )}
              {mode === "login" && (
                <div className="flex items-center justify-between">
                  <label className="flex items-center gap-2 text-caption text-fg-2">
                    <input
                      type="checkbox"
                      checked={remember}
                      disabled={busy || forgetting}
                      onChange={(e) => void changeRemember(e.target.checked)}
                    />
                    {t("simple.auth.remember")}
                  </label>
                  <button
                    type="button"
                    disabled={
                      busy || changingProxy || !settings?.passwordResetEnabled
                    }
                    className="text-caption text-fg-2 hover:text-action disabled:opacity-40"
                    onClick={() => changeMode("forgot")}
                  >
                    {t("simple.auth.forgot")}
                  </button>
                </div>
              )}
              {needsAgreement && (
                <section className="space-y-2 text-caption">
                  {agreements.map((doc, index) => (
                    <details key={index}>
                      <summary className="cursor-pointer text-action">
                        {doc.title}
                      </summary>
                      <div
                        tabIndex={0}
                        className="mt-2 max-h-40 overflow-y-auto whitespace-pre-wrap break-words text-fg-2"
                      >
                        {doc.content}
                      </div>
                    </details>
                  ))}
                  <label className="flex items-center gap-2">
                    <input
                      type="checkbox"
                      checked={accepted}
                      onChange={(e) => setAccepted(e.target.checked)}
                      required
                    />
                    {t("simple.auth.agree")}
                  </label>
                </section>
              )}
              <Button
                className="w-full"
                disabled={
                  busy ||
                  sending ||
                  changingProxy ||
                  settingsLoading ||
                  forgetting ||
                  !settings ||
                  (needsAgreement && !accepted) ||
                  (mode === "register" && !settings.registrationEnabled) ||
                  (mode === "forgot" && !settings.passwordResetEnabled)
                }
              >
                {busy ? (
                  <Loader2 className="me-2 h-4 w-4 animate-spin" />
                ) : null}
                {mode === "forgot"
                  ? t("simple.auth.sendReset")
                  : mode === "register"
                    ? t("simple.auth.register")
                    : t("simple.auth.login")}
                {!busy && <ArrowRight className="ms-2 h-4 w-4" />}
              </Button>
            </form>
          )}
          {displayedError && (
            <p role="alert" className="mt-4 text-body text-destructive">
              {displayedError}
            </p>
          )}
          {(connectionFailed || (loginNetworkFailed && proxyAction)) && (
            <div className="mt-3 flex flex-wrap items-center gap-2">
              {connectionFailed && (
                <Button
                  type="button"
                  variant="ghost"
                  disabled={busy || sending || changingProxy}
                  onClick={retrySettings}
                >
                  {t("simple.auth.reconnect")}
                </Button>
              )}
              {proxyAction && (
                <Button
                  type="button"
                  variant="outline"
                  className="h-auto min-h-control whitespace-normal py-1"
                  disabled={busy || sending || changingProxy}
                  onClick={() => void changeProxyAndRetry()}
                >
                  {changingProxy && (
                    <Loader2 className="me-2 h-4 w-4 animate-spin" />
                  )}
                  {proxyAction}
                </Button>
              )}
            </div>
          )}
          {error.includes("请先退出当前账号") && (
            <Button
              type="button"
              variant="outline"
              className="mt-3 w-full"
              disabled={busy}
              onClick={() => void clearPreviousAccount()}
            >
              {t("simple.auth.signOutLocal")}
            </Button>
          )}
          {notice && (
            <p role="status" className="mt-4 flex gap-2 text-body text-fg-2">
              <Check className="mt-0.5 h-4 w-4 shrink-0" />
              {notice}
            </p>
          )}
          {mode === "login" && (
            <p className="mt-7 text-center text-body text-fg-3">
              {t("simple.auth.noAccount")}{" "}
              <button
                type="button"
                className="font-medium text-action disabled:opacity-40"
                onClick={() => changeMode("register")}
                disabled={
                  busy || changingProxy || !settings?.registrationEnabled
                }
              >
                {t("simple.auth.signup")}
              </button>
            </p>
          )}
        </div>
      </main>
    </div>
  );
}
