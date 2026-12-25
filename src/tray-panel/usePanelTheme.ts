import { useEffect, useLayoutEffect, useMemo, useReducer, useState } from "react";
import {
  readTheme,
  resolveTheme,
  systemDarkQuery,
  THEME_STORAGE_KEY,
} from "@/lib/theme";
import { setThemeClasses, subscribeMediaChange } from "@/lib/themeEffects";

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
  const [media] = useState(systemDarkQuery);
  const [revision, refresh] = useReducer((value: number) => value + 1, 0);
  // The first layout sent for a placement reveals the native window. Resolve
  // during that render, even if no storage event arrived while it was hidden.
  const { choice, dark } = useMemo(
    () => resolveTheme(readTheme(), media),
    [media, refreshKey, revision],
  );

  useEffect(() => {
    const unsubscribe = subscribeMediaChange(media, refresh);
    const onStorage = (event: StorageEvent) => {
      if (event.key === THEME_STORAGE_KEY) refresh();
    };
    window.addEventListener("storage", onStorage);
    return () => {
      unsubscribe?.();
      window.removeEventListener("storage", onStorage);
    };
  }, [media]);

  useLayoutEffect(() => {
    setThemeClasses(document.documentElement, dark);
  }, [dark]);

  return { dark, explicit: choice === "system" ? null : dark };
}
