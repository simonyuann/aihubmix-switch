import "@testing-library/jest-dom";
import { afterAll, afterEach, beforeAll, vi } from "vitest";
import { cleanup } from "@testing-library/react";
import i18n from "i18next";
import zh from "@/i18n/locales/zh.json";
import en from "@/i18n/locales/en.json";
import { initReactI18next } from "react-i18next";
import { server } from "./msw/server";
import { resetProviderState } from "./msw/state";
import "./msw/tauriMocks";

// A request without a handler fails the test that made it, instead of only
// logging while the component quietly takes its error path.
const unhandledRequests: string[] = [];

beforeAll(async () => {
  server.listen({
    onUnhandledRequest: (request) => {
      unhandledRequests.push(`${request.method} ${request.url}`);
    },
  });
  await i18n.use(initReactI18next).init({
    lng: "zh",
    fallbackLng: "zh",
    // Leave the default bundle empty so ensureLocaleLoaded can still load the
    // full catalog. Component tests only need the simple UI as a fallback.
    fallbackNS: "simpleUiTest",
    resources: {
      zh: { translation: {}, simpleUiTest: { simple: zh.simple } },
      en: { translation: {}, simpleUiTest: { simple: en.simple } },
    },
    interpolation: {
      escapeValue: false,
    },
  });
});

afterEach(() => {
  cleanup();
  // 页面数据的本地缓存（src/lib/localCache.ts）和用量页记住的选择不能从一个用例带到下一个
  const storageKeys = Array.from({ length: localStorage.length }, (_, index) =>
    localStorage.key(index),
  );
  for (const key of storageKeys) {
    if (!key) continue;
    if (
      key.startsWith("cc-switch-cache:") ||
      key.startsWith("cc-switch.usage.")
    )
      localStorage.removeItem(key);
  }
  resetProviderState();
  server.resetHandlers();
  vi.clearAllMocks();
  const unhandled = unhandledRequests.splice(0);
  if (unhandled.length > 0) {
    throw new Error(
      `Requests without an MSW handler (add one to tests/msw/handlers.ts or server.use it in the test):\n${unhandled.join("\n")}`,
    );
  }
});

afterAll(() => {
  server.close();
});
