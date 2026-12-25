import { invoke } from "@tauri-apps/api/core";

export type WindowTheme = "light" | "dark" | "system";

export const hostApi = {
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
