import React, {
  createContext,
  useContext,
  useEffect,
  useMemo,
  useState,
} from "react";
import { hostApi } from "@/lib/api/host";
import {
  readTheme,
  THEME_STORAGE_KEY,
  type WindowTheme as Theme,
} from "@/lib/theme";
import { observeTheme, setThemeClasses } from "@/lib/themeEffects";

interface ThemeProviderProps {
  children: React.ReactNode;
  defaultTheme?: Theme;
  storageKey?: string;
}

interface ThemeContextValue {
  theme: Theme;
  setTheme: (theme: Theme) => void;
}

const ThemeProviderContext = createContext<ThemeContextValue | undefined>(
  undefined,
);

/**
 * 切换 html 上的 light / dark。切换期间暂停所有过渡（`.theme-switching`），
 * 否则各处的 transition-colors 会让颜色一块块慢慢变过去。
 */
function applyColorScheme(isDark: boolean) {
  const root = window.document.documentElement;
  if (
    root.classList.contains("dark") === isDark &&
    root.classList.contains("light") === !isDark
  ) {
    return;
  }
  root.classList.add("theme-switching");
  setThemeClasses(root, isDark);
  // 强制重排一次，让不带过渡的新颜色先落定，再在第二帧恢复过渡。
  void window.document.body?.offsetHeight;
  window.requestAnimationFrame(() => {
    window.requestAnimationFrame(() => {
      root.classList.remove("theme-switching");
    });
  });
}

async function syncNativeTheme(theme: Theme) {
  try {
    // Tauri needs "system" to release a native title bar override.
    await hostApi.setWindowTheme(theme);
  } catch (error) {
    console.debug("Failed to set native window theme:", error);
  }
}

export function ThemeProvider({
  children,
  defaultTheme = "system",
  storageKey = THEME_STORAGE_KEY,
}: ThemeProviderProps) {
  const [theme, setThemeState] = useState(() =>
    readTheme(storageKey, defaultTheme),
  );

  useEffect(() => {
    try {
      window.localStorage.setItem(storageKey, theme);
    } catch {
      // The current window can still switch themes without persistence.
    }
  }, [theme, storageKey]);

  useEffect(() => {
    return observeTheme(theme, ({ dark }) => applyColorScheme(dark));
  }, [theme]);

  useEffect(() => {
    void syncNativeTheme(theme);
  }, [theme]);

  const value = useMemo<ThemeContextValue>(
    () => ({
      theme,
      setTheme: (nextTheme: Theme) => {
        if (nextTheme === theme) return;
        setThemeState(nextTheme);
      },
    }),
    [theme],
  );

  return (
    <ThemeProviderContext.Provider value={value}>
      {children}
    </ThemeProviderContext.Provider>
  );
}

export function useTheme() {
  const context = useContext(ThemeProviderContext);
  if (context === undefined) {
    throw new Error("useTheme must be used within a ThemeProvider");
  }
  return context;
}
