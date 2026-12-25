import { readFileSync } from "node:fs";
import path from "node:path";
import { defineConfig, transformWithEsbuild, type Plugin } from "vite";
import react from "@vitejs/plugin-react";
import { codeInspectorPlugin } from "code-inspector-plugin";

// Compile the same dependency-free policy as the renderer. The CSP hash
// covers the exact classic script bytes, before either module entry runs.
const firstPaintTheme: Plugin = {
  name: "first-paint-theme",
  transformIndexHtml: {
    order: "pre",
    async handler(html) {
      const file = path.resolve(__dirname, "src/lib/theme.ts");
      const source = readFileSync(file, "utf8");
      const { code } = await transformWithEsbuild(
        source +
          '\ndocument.documentElement.classList.toggle("dark", resolveTheme(readTheme()).dark);',
        file,
        {
          format: "iife",
          target: "es2018",
          minify: true,
          sourcemap: false,
          tsconfigRaw: "{}",
        },
      );
      return html.replace(
        "<!-- first-paint-theme -->",
        () => `<script>${code.trim()}</script>`,
      );
    },
  },
};

export default defineConfig(({ command }) => ({
  root: "src",
  plugins: [
    firstPaintTheme,
    command === "serve" &&
      codeInspectorPlugin({
        bundler: "vite",
      }),
    react(),
  ].filter(Boolean),
  base: "./",
  build: {
    outDir: "../dist",
    emptyOutDir: true,
    rollupOptions: {
      // 托盘面板是单独的入口，不加载主界面
      input: {
        main: path.resolve(__dirname, "src/index.html"),
        "tray-panel": path.resolve(__dirname, "src/tray-panel.html"),
      },
    },
  },
  server: {
    port: 3000,
    strictPort: true,
  },
  resolve: {
    alias: {
      "@": path.resolve(__dirname, "./src"),
    },
  },
  clearScreen: false,
  envPrefix: ["VITE_", "TAURI_"],
}));
