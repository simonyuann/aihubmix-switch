import { useEffect, useState } from "react";
import {
  observeTheme,
  readTheme,
  resolveTheme,
  setThemeClasses,
  THEME_STORAGE_KEY,
} from "@/lib/theme";

export interface PanelTheme {
  dark: boolean;
  /** 用户选定的深浅色；跟随系统时为 null（窗口外观交回系统） */
  explicit: boolean | null;
}

/**
 * 面板是常驻的独立 WebView：不用主界面的 ThemeProvider（它会改主窗口的原生主题），
 * 只读主界面存在 localStorage 的选择，另一个窗口改了或系统深浅色变了都跟着变。
 * `refreshKey` 变化（每次弹出）时也重新读一次。
 */
export function usePanelTheme(refreshKey: unknown): PanelTheme {
  const [{ choice, dark }, setTheme] = useState(() => resolveTheme(readTheme()));

  useEffect(() => {
    return observeTheme(readTheme, setTheme);
  }, [refreshKey]);

  useEffect(() => {
    const onStorage = (event: StorageEvent) => {
      if (event.key === THEME_STORAGE_KEY) setTheme(resolveTheme(readTheme()));
    };
    window.addEventListener("storage", onStorage);
    return () => window.removeEventListener("storage", onStorage);
  }, []);

  useEffect(() => {
    setThemeClasses(document.documentElement, dark);
  }, [dark]);

  return { dark, explicit: choice === "system" ? null : dark };
}
