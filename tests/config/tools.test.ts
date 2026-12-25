import { expect, it } from "vitest";
import {
  cliToolForApp,
  TOOL_APP_IDS,
  TOOL_NAMES,
  toolDisplayName,
} from "@/config/cliTools";
import { APP_DISPLAY_NAME } from "@/config/appConfig";
import { APP_IDS } from "@/config/appSpecs";
import backendTools from "./tools.json";

// tools.json 由后端测试 tools_match_shared_fixture 从 TOOLS 生成：
// 前端管理的工具和后端一一对应，提示里用的名字也一样。
it("manages the same tools under the same names as the backend", () => {
  expect(TOOL_NAMES).toEqual(Object.keys(backendTools));
  expect(
    Object.fromEntries(TOOL_NAMES.map((tool) => [tool, toolDisplayName(tool)])),
  ).toEqual(backendTools);
});

it("maps CLI tools to apps without duplicating Qoder or including desktop-only rows", () => {
  expect(TOOL_APP_IDS.grok).toBe("grokbuild");
  expect(TOOL_APP_IDS.qodercn).toBe("qoder");
  expect([...new Set(TOOL_NAMES.map((tool) => TOOL_APP_IDS[tool]))]).toEqual(
    APP_IDS.filter(
      (app) => !["claude-desktop", "workbuddy", "zcode"].includes(app),
    ),
  );
  for (const tool of TOOL_NAMES) {
    const edition = tool === "qodercn" ? "qodercn" : "qoder";
    expect(cliToolForApp(TOOL_APP_IDS[tool], edition)).toBe(tool);
  }
});

it("keeps the CLI and edition qualifiers specific to tool messages", () => {
  expect(
    TOOL_NAMES.filter(
      (tool) => toolDisplayName(tool) !== APP_DISPLAY_NAME[TOOL_APP_IDS[tool]],
    ),
  ).toEqual(["agy", "qodercn"]);
  expect(toolDisplayName("future-tool")).toBe("future-tool");
  expect(toolDisplayName("constructor")).toBe("constructor");
});
