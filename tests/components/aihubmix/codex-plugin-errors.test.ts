import { describe, expect, it } from "vitest";
import { codexMarketError } from "@/lib/codexPluginMarket";

describe("plugin market error messages", () => {
  it.each([
    ["CLI_DENIED", "执行权限"],
    ["CACHE_DENIED", "插件缓存"],
    ["HOME_DENIED", "数据目录"],
    ["TEMP_DENIED", "临时目录"],
    ["BUSY", "占用"],
    ["ACCESS_DENIED", "访问被拒绝"],
    ["DISK_FULL", "磁盘空间"],
    ["PROVIDER_MISSING", "供应商"],
    ["CONFIG_INVALID", "config.toml"],
    ["MANIFEST_MISSING", "社区插件清单"],
    ["LIST_FAILED", "本机插件市场"],
    ["INSTALLED_FAILED", "已安装插件"],
  ])("maps %s without leaking a raw error", (suffix, hint) => {
    const code = `CODEX_MARKET_${suffix}`;
    expect(codexMarketError(new Error(code), "generic")).toContain(hint);
    expect(codexMarketError(`${code} secret`, "generic")).toBe("generic");
  });
  it.each([
    "插件市场目录不存在",
    "插件市场归属无法确认",
    "插件市场来源无法确认",
    "无法读取插件市场状态",
    "无法读取已安装插件状态",
    "Codex 返回的插件状态无法识别",
  ])("keeps the local failure specific: %s", (reason) => {
    expect(codexMarketError(reason, "generic")).not.toBe("generic");
    expect(codexMarketError(`${reason} secret`, "generic")).toBe("generic");
  });
  it("explains a GitHub network failure without exposing raw process errors", () => {
    expect(
      codexMarketError("CODEX_MARKET_GIT_NETWORK_ERROR", "generic"),
    ).toContain("无法连接 GitHub");
    expect(
      codexMarketError("fatal: failed to connect token=secret", "generic"),
    ).toBe("generic");
  });
  it("only displays explicit safe backend messages", () => {
    expect(codexMarketError("插件目录已更新，请刷新后再安装", "generic")).toBe(
      "插件目录已更新，请刷新后再安装",
    );
    expect(codexMarketError(new Error("untrusted credential"), "generic")).toBe(
      "generic",
    );
  });
});
