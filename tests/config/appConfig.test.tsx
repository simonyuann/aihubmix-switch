import { describe, expect, it } from "vitest";
import {
  APP_DISPLAY_NAME,
  appDisplayName,
  DEFAULT_VISIBLE_APPS,
  getAppLabel,
  orderAppIds,
} from "@/config/appConfig";
import { APP_IDS, appHas, isKnownAppId } from "@/config/appSpecs";

describe("app identity", () => {
  it("keeps every app visible and pairs its full name with the default order", () => {
    expect(Object.entries(DEFAULT_VISIBLE_APPS)).toEqual(
      APP_IDS.map((id) => [id, true]),
    );
    expect(APP_IDS.map((id) => APP_DISPLAY_NAME[id])).toEqual([
      "Claude Code",
      "Claude Desktop",
      "Codex",
      "Gemini CLI",
      "Grok Build",
      "OpenCode",
      "OpenClaw",
      "Hermes",
      "Pi",
      "MiniMax Code",
      "Kimi Code",
      "DeepSeek Harness",
      "Antigravity",
      "Oh My Pi",
      "GitHub Copilot CLI",
      "WorkBuddy",
      "CodeBuddy CLI",
      "ZCode",
      "Qoder CLI",
    ]);
  });

  it("keeps compact labels for proxy and deep-link messages", () => {
    expect(
      APP_IDS.filter((id) => getAppLabel(id) !== APP_DISPLAY_NAME[id]),
    ).toEqual(["claude", "gemini", "copilot"]);
    expect(["claude", "gemini", "copilot"].map(getAppLabel)).toEqual([
      "Claude",
      "Gemini",
      "Copilot CLI",
    ]);
  });

  it("recognizes registered ids independently of their capabilities", () => {
    for (const id of APP_IDS) {
      expect(isKnownAppId(id)).toBe(true);
      expect(appDisplayName(id)).toBe(APP_DISPLAY_NAME[id]);
    }
    expect(appHas("claude-desktop", "skills")).toBe(false);
  });

  it("rejects non-string ids without coercing them to property names", () => {
    const invalid = [["codex"], { toString: () => "codex" }, {}, null];
    for (const id of invalid) {
      expect(isKnownAppId(id)).toBe(false);
    }
    expect(isKnownAppId(Object.create(null))).toBe(false);
  });

  it.each(["future-app", "constructor", "__proto__", "toString"])(
    "preserves the raw label for %s without accepting it as an app",
    (id) => {
      expect(isKnownAppId(id)).toBe(false);
      expect(appHas(id, "skills")).toBe(false);
      expect(appDisplayName(id)).toBe(id);
      expect(getAppLabel(id)).toBe(id);
      expect(orderAppIds([id])).toEqual(APP_IDS);
    },
  );
});

describe("orderAppIds", () => {
  it("falls back to the default order when nothing is saved", () => {
    expect(orderAppIds(undefined)).toEqual(APP_IDS);
    expect(orderAppIds([])).toEqual(APP_IDS);
  });

  it("keeps the saved order and drops unknown or repeated ids", () => {
    const saved = [...APP_IDS].reverse();
    expect(orderAppIds(["future-app", ...saved, "claude"])).toEqual(saved);
  });

  it("drops malformed stored entries without duplicating valid apps", () => {
    const saved = JSON.parse('[["codex"], {}, null, "pi", "codex"]');
    expect(orderAppIds(saved)).toEqual(orderAppIds(["pi", "codex"]));
  });

  it("puts an app missing from the saved order after its default predecessor", () => {
    const saved = APP_IDS.filter((app) => app !== "kimi");
    const [first, ...rest] = saved;
    // 把 mcode（kimi 默认的前一个）挪到最后，kimi 应跟着它
    const moved = [first, ...rest.filter((app) => app !== "mcode"), "mcode"];
    expect(orderAppIds(moved)).toEqual([...moved, "kimi"]);
    expect(orderAppIds(APP_IDS.filter((app) => app !== "claude"))[0]).toBe(
      "claude",
    );
  });
  it("uses page-specific defaults without changing the shared default order", () => {
    const defaults = [...APP_IDS].reverse();
    expect(orderAppIds(undefined, defaults)).toEqual(defaults);
    expect(orderAppIds([], defaults)).toEqual(defaults);
    const [first, ...rest] = defaults;
    expect(orderAppIds(rest, defaults)).toEqual([first, ...rest]);
    expect(orderAppIds(undefined)).toEqual(APP_IDS);
  });
});
