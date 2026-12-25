// Vite also compiles this module into the first-paint script. Keep it free of
// imports and side effects so the inline policy works before modules load.
export const THEME_STORAGE_KEY = "cc-switch-theme";
export type ColorScheme = "light" | "dark";
export type WindowTheme = ColorScheme | "system";

export function readTheme(
  key = THEME_STORAGE_KEY,
  fallback: WindowTheme = "system",
): WindowTheme {
  if (typeof window === "undefined") return fallback;
  try {
    const stored = window.localStorage.getItem(key);
    if (stored === "light" || stored === "dark" || stored === "system") {
      return stored;
    }
  } catch {
    // Storage can be unavailable in a restricted webview.
  }
  return fallback;
}

export function systemDarkQuery() {
  if (typeof window === "undefined") return undefined;
  try {
    return window.matchMedia?.("(prefers-color-scheme: dark)");
  } catch {
    return undefined;
  }
}

export function resolveTheme(
  choice: WindowTheme,
  media = choice === "system" ? systemDarkQuery() : undefined,
) {
  const dark =
    choice === "system" ? (media?.matches ?? false) : choice === "dark";
  return { choice, dark };
}
