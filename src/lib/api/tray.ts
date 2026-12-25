import { invoke } from "@tauri-apps/api/core";
import type { AppId } from "./types";
import { SETTINGS_SECTIONS, type SettingsSection } from "@/lib/navigation";
import { APP_IDS } from "@/config/appSpecs";

/** 托盘让主界面去的地方（后端 `tray::TrayNavigation`）。 */
export interface TrayNavigation {
  app?: AppId;
  section?: SettingsSection;
  /** `needsRoute`：弹「需要路由」对话框；`add`：开始添加供应商 */
  intent?: "needsRoute" | "add";
  providerId?: string;
}

interface RawTrayNavigation {
  app?: string;
  section?: string;
  intent?: string;
  providerId?: unknown;
}

export function parseTrayNavigation(
  raw: RawTrayNavigation | null | undefined,
): TrayNavigation | null {
  if (!raw) return null;
  const section = SETTINGS_SECTIONS.find((s) => s === raw.section);
  if (section) return { section };
  const app = APP_IDS.find((id) => id === raw.app);
  if (!app) return null;
  const intent =
    raw.intent === "needsRoute" || raw.intent === "add"
      ? raw.intent
      : undefined;
  if (typeof raw.providerId !== "string" || !raw.providerId.trim()) {
    return intent === "needsRoute" ? { app } : { app, intent };
  }
  return { app, intent, providerId: raw.providerId };
}

export const trayApi = {
  async takeNavigation(): Promise<TrayNavigation | null> {
    const raw = await invoke<RawTrayNavigation | null>("take_tray_navigation");
    return parseTrayNavigation(raw);
  },

  reportAppPageSeen(appType: AppId): Promise<void> {
    return invoke("tray_app_page_seen", { appType });
  },
};
