import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import path from "node:path";
import { afterEach, beforeAll, expect, it, vi } from "vitest";
import { readTheme, resolveTheme, THEME_STORAGE_KEY } from "@/lib/theme";

const read = (file: string) =>
  readFileSync(path.resolve(__dirname, "../..", file), "utf8");
const root = document.documentElement;
const initialClass = root.className;
// Inline scripts run in jsdom's own window, separate from Vitest's globals.
declare const jsdom: { window: Window & typeof globalThis };
const view = jsdom.window;
const originalMedia = view.matchMedia;

vi.mock("code-inspector-plugin", () => ({ codeInspectorPlugin: () => null }));

function inlineTheme(source: string) {
  const html = new DOMParser().parseFromString(source, "text/html");
  const scripts = html.head.querySelectorAll("script");
  expect(scripts).toHaveLength(1);
  expect(scripts[0].attributes).toHaveLength(0);
  return scripts[0].textContent!;
}

async function renderEntries() {
  const { default: configure } = await vi.importActual<{
    default: (env: { command: string }) => {
      plugins: Array<{
        name: string;
        transformIndexHtml: {
          order: string;
          handler(html: string): Promise<string>;
        };
      }>;
    };
  }>("../../vite.config.ts");
  const snippets = new Set<string>();
  for (const command of ["serve", "build"]) {
    const plugin = configure({ command }).plugins.find(
      (item) => item.name === "first-paint-theme",
    )!;
    expect(plugin.transformIndexHtml.order).toBe("pre");
    for (const file of ["src/index.html", "src/tray-panel.html"]) {
      const html = await plugin.transformIndexHtml.handler(read(file));
      snippets.add(inlineTheme(html));
    }
  }
  expect(snippets.size).toBe(1);
  return [...snippets][0];
}

let script: string;
beforeAll(async () => {
  // esbuild expects the byte array constructor from Node's TextEncoder realm.
  vi.stubGlobal("Uint8Array", new TextEncoder().encode("").constructor);
  try {
    script = await renderEntries();
  } finally {
    vi.unstubAllGlobals();
  }
});

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  view.matchMedia = originalMedia;
  root.className = initialClass;
});

it("allows only the shared first-paint script alongside local assets", () => {
  const { csp }: { csp: string } = JSON.parse(
    read("src-tauri/tauri.conf.json"),
  ).app.security;
  const digest = createHash("sha256").update(script).digest("base64");
  const directives = csp
    .split(/;\s*/)
    .filter((part) => part.startsWith("script-src"));
  expect(directives).toEqual([`script-src 'self' 'sha256-${digest}'`]);
});

it.each([
  { stored: "dark", osDark: false, dark: true },
  { stored: "light", osDark: true, dark: false },
  { stored: "system", osDark: true, dark: true },
  { stored: null, osDark: false, dark: false },
  { stored: null, osDark: true, dark: true },
  { stored: "", osDark: true, dark: true },
  { stored: "invalid", osDark: true, dark: true },
  { stored: "blocked", osDark: true, dark: true },
  { stored: "system", osDark: null, dark: false },
])(
  "matches runtime for $stored with system dark = $osDark",
  ({ stored, osDark, dark }) => {
    vi.stubGlobal("window", view);
    vi.spyOn(view.Storage.prototype, "getItem").mockImplementation((key) => {
      if (stored === "blocked") throw new Error("Storage unavailable");
      return key === THEME_STORAGE_KEY ? stored : null;
    });
    view.matchMedia = (query) => {
      if (osDark === null) throw new Error("Media queries unavailable");
      return {
        matches: query === "(prefers-color-scheme: dark)" && osDark,
      } as MediaQueryList;
    };
    root.className = dark ? "other" : "other dark";
    const node = document.createElement("script");
    node.textContent = script;
    document.head.append(node);
    node.remove();

    expect(root.classList.contains("dark")).toBe(dark);
    expect(root.classList.contains("dark")).toBe(resolveTheme(readTheme()).dark);
    expect(root).toHaveClass("other");
    expect(root).not.toHaveClass("light");
  },
);
