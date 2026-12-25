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

function darkPreference() {
  if (typeof window === "undefined") return undefined;
  return window.matchMedia?.("(prefers-color-scheme: dark)");
}

export function resolveTheme(
  choice: WindowTheme,
  media = choice === "system" ? darkPreference() : undefined,
) {
  const dark =
    choice === "system" ? (media?.matches ?? false) : choice === "dark";
  return { choice, dark };
}

/** The main window owns its preference. A persistent tray reads it on demand. */
export function observeTheme(
  source: WindowTheme | (() => WindowTheme),
  apply: (theme: ReturnType<typeof resolveTheme>) => void,
) {
  const media =
    typeof source === "function" || source === "system"
      ? darkPreference()
      : undefined;
  const update = () => {
    const choice = typeof source === "function" ? source() : source;
    apply(resolveTheme(choice, media));
  };
  update();
  if (typeof media?.addEventListener === "function") {
    media.addEventListener("change", update);
    return () => media.removeEventListener("change", update);
  }
  if (typeof media?.addListener === "function") {
    media.addListener(update);
    return () => media.removeListener(update);
  }
  return undefined;
}

export function setThemeClasses(root: HTMLElement, dark: boolean) {
  root.classList.toggle("dark", dark);
  root.classList.toggle("light", !dark);
}
