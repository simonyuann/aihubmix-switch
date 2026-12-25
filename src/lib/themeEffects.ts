import { resolveTheme, systemDarkQuery, type WindowTheme } from "./theme";

/** Older WebKit exposes only the MediaQueryList listener API. */
export function subscribeMediaChange(
  media: MediaQueryList | undefined,
  update: () => void,
) {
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

export function observeTheme(
  choice: WindowTheme,
  apply: (theme: ReturnType<typeof resolveTheme>) => void,
) {
  const media = choice === "system" ? systemDarkQuery() : undefined;
  const update = () => apply(resolveTheme(choice, media));
  update();
  return subscribeMediaChange(media, update);
}

export function setThemeClasses(root: HTMLElement, dark: boolean) {
  root.classList.toggle("dark", dark);
  root.classList.toggle("light", !dark);
}
