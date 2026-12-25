import { invoke } from "@tauri-apps/api/core";

export type WindowTheme = "light" | "dark" | "system";

// Shared by the startup query and legacy configLoadError events. Older
// events can omit fields present in a complete native InitErrorPayload.
export interface InitErrorPayload {
  path?: string;
  error?: string;
  kind?: string;
  db_version?: number;
  supported_version?: number;
}

export const hostApi = {
  getInitError(): Promise<InitErrorPayload | null> {
    return invoke("get_init_error");
  },

  setWindowTheme(theme: WindowTheme): Promise<void> {
    return invoke("set_window_theme", { theme });
  },

  /** Rust validates the target. Session links may include mailto links. */
  openExternalLink(url: string): Promise<boolean> {
    return invoke("open_external", { url });
  },

  revealSessionPath(path: string): Promise<boolean> {
    return invoke("reveal_session_path", { path });
  },
};
