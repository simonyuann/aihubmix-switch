import { invoke } from "@tauri-apps/api/core";
import type { Provider } from "@/types";
import type { AppId } from "./types";

export interface KeyInfo {
  id: number;
  name: string;
  keyMasked: string;
  groupId: number | null;
  groupName: string;
  status: string;
  quotaUsed: number | null;
  quota: number | null;
  expiresAt?: string | null;
  createdAt: string;
  local: boolean;
}
export interface LegacyMapping {
  app: string;
  appLabel: string;
  model: string;
}
export interface AccountState {
  sessionOffline?: boolean;
  legacyMappings?: LegacyMapping[];
  relayBaseUrl: string;
  account: {
    loggedIn: boolean;
    email: string | null;
    userId: string | number | null;
  };
  localKeys: KeyInfo[];
  legacyData: boolean;
  storageError: string | null;
}
export interface LogoutResult extends AccountState {
  logoutNotice?: string;
  revocationWarning?: string;
}
export interface AuthSettings {
  registrationEnabled: boolean;
  emailVerifyEnabled: boolean;
  passwordResetEnabled: boolean;
  invitationCodeEnabled: boolean;
  captchaRequired: boolean;
  agreements: { title: string; content: string }[];
}
interface Credentials {
  email: string;
  password: string;
  emailCode?: string;
  invitationCode?: string;
}
type LoginRequest =
  | (Credentials & { remember?: boolean; useSavedPassword?: boolean })
  | (Omit<Credentials, "password"> & {
      password?: string;
      remember: true;
      useSavedPassword: true;
    });

interface Model {
  id: string;
  name: string;
  contextWindow?: number;
  maxTokens?: number;
  reasoning?: boolean;
  reasoningLevels?: string[];
  defaultReasoningLevel?: string;
  input?: string[];
}

// Only the applications for which aihubmix/draft.rs builds a provider.
type DraftApp =
  | "claude"
  | "claude-desktop"
  | "codex"
  | "gemini"
  | "agy"
  | "grokbuild"
  | "opencode"
  | "mcode"
  | "dsh"
  | "openclaw"
  | "pi"
  | "omp"
  | "hermes"
  | "kimi";

export interface GroupInfo {
  id: number;
  name: string;
  description: string;
  platform: string;
  rateMultiplier: number;
  allowMessagesDispatch: boolean;
  subscriptionType: string;
}
export interface ToolCard {
  provider: Provider;
  configured: boolean;
  keyMasked: string;
  verificationPending?: boolean;
  platform?: string;
  groupId?: number;
  selectedKeyId?: number | null;
  imageModel?: string | null;
  inLive?: boolean | null;
}
export interface ToolCards {
  cards: ToolCard[];
  groups: GroupInfo[];
  currentProviderId: string | null;
  codexDirect?: boolean;
  warning: string | null;
}
interface ToolSelection {
  app: AppId;
  providerId: string;
  keyId?: number | null;
}
interface SavedToolCard {
  providerId: string;
  saved: true;
  warnings: string[];
  selectedModel: string | null;
}
interface CodexImageTarget {
  app: "codex";
  groupId: number;
  providerId: string;
}

export interface RechargeMethod {
  id: string;
  name: string;
  minAmount: number;
  maxAmount: number;
  feeRate: number;
}
export interface RechargeOrder {
  id: number;
  amount: number | null;
  payAmount: number | null;
  bonusAmount: number | null;
  currency: string;
  method: string;
  status: string;
  createdAt: string;
  expiresAt: string;
  tradeNo: string;
  checkoutWarning?: string;
  qrCode?: string;
  payUrl?: string;
}
export interface WalletBalance {
  email: string;
  balance: number | null;
  currency: string;
}
export interface RechargeOverview extends WalletBalance {
  enabled: boolean;
  minAmount: number;
  maxAmount: number;
  methods: RechargeMethod[];
  orders: RechargeOrder[];
}
export interface Announcement {
  id: number;
  title: string;
  content: string;
  notifyMode: string;
  readAt: string | null;
  createdAt: string;
}

type Command<Request, Response> = { request: Request; response: Response };

// Mirrors aihubmix_dispatch and its service, tools and payments branches.
type Commands = {
  state: Command<null, AccountState>;
  refresh: Command<null, AccountState>;
  session: Command<null, AccountState>;
  login: Command<LoginRequest, AccountState>;
  register: Command<Credentials, AccountState>;
  logout: Command<null, LogoutResult>;
  "remembered-login": Command<null, string | null>;
  "forget-remembered-login": Command<null, null>;
  "auth-settings": Command<null, AuthSettings>;
  "auth-proxy-enabled": Command<null, boolean>;
  "auth-set-follow-system": Command<{ enabled: boolean }, null>;
  "auth-reset-proxy": Command<null, null>;
  "send-code": Command<{ email: string }, { sent: true }>;
  "forgot-password": Command<{ email: string }, { sent: true }>;
  "registration-diagnostics": Command<null, string>;
  "support-contact": Command<null, { contactInfo: string }>;

  groups: Command<null, GroupInfo[]>;
  keys: Command<null, KeyInfo[]>;
  "get-key": Command<{ id: number }, string>;
  "create-key": Command<
    { groupId: number; name?: string },
    { info: KeyInfo; state: AccountState; warning: string | null }
  >;
  "delete-key": Command<{ id: number }, AccountState>;
  models: Command<{ id: number }, Model[]>;
  provider: Command<
    {
      app: DraftApp;
      keyId: number;
      model: string;
      effort?:
        | ""
        | "none"
        | "minimal"
        | "low"
        | "medium"
        | "high"
        | "xhigh"
        | "max";
    },
    Provider
  >;

  "tool-cards": Command<{ app: AppId }, ToolCards>;
  "create-tool-card": Command<
    { app: AppId; groupId: number },
    { providerId: string }
  >;
  "save-tool-key": Command<ToolSelection, SavedToolCard>;
  "start-tool-card": Command<ToolSelection, SavedToolCard>;
  "remove-tool-card": Command<
    { app: AppId; groupId: number; providerId: string; replacementId?: string },
    { removed: true; warnings?: never } | SavedToolCard
  >;
  "set-codex-connection": Command<
    { app: "codex"; direct: boolean; providerId: string | null },
    { restartRequired: boolean }
  >;
  "tool-image-models": Command<CodexImageTarget, Pick<Model, "id" | "name">[]>;
  "set-tool-image-model": Command<
    CodexImageTarget & { model: string | null },
    { model: string | null; restartRequired: boolean }
  >;

  announcements: Command<null, Announcement[]>;
  "announcement-read": Command<{ id: number }, null>;
  "payment-overview": Command<null, RechargeOverview>;
  "payment-balance": Command<null, WalletBalance>;
  "payment-create": Command<{ amount: string; method: string }, RechargeOrder>;
  "payment-order": Command<{ id: number }, RechargeOrder>;
  "payment-verify": Command<{ id: number }, RechargeOrder>;
  "payment-cancel": Command<{ id: number }, RechargeOrder>;

  // Legacy service operations remain gated by the desktop product policy.
  "set-base": Command<{ baseUrl: string }, AccountState>;
  "save-key": Command<{ apiKey: string; name?: string }, AccountState>;
  "remove-local-key": Command<{ id: number }, AccountState>;
  "legacy-import": Command<null, AccountState>;
  "open-legacy-backups": Command<null, null>;
};

// Keep each command paired with its payload even when a caller handles a union.
export type DispatchArgs<K extends keyof Commands = keyof Commands> = {
  [C in K]: Commands[C]["request"] extends null
    ? [command: C]
    : [command: C, payload: Commands[C]["request"]];
}[K];

export async function dispatch<Args extends DispatchArgs>(
  ...[command, payload]: Args
): Promise<Commands[Args[0]]["response"]> {
  try {
    return await invoke("aihubmix_dispatch", {
      command,
      payload: payload ?? null,
    });
  } catch (error) {
    if (
      !["login", "register", "session", "state"].includes(command) &&
      String(error).startsWith("AUTH_REQUIRED:")
    ) {
      window.dispatchEvent(new Event("aihubmix:session-expired"));
    }
    throw error;
  }
}
