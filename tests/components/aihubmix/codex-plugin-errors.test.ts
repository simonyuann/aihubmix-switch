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
  ])("maps %s without leaking a raw error", (suffix, hint) => {
    const code = `CODEX_MARKET_${suffix}`;
    expect(codexMarketError(new Error(code), "generic")).toContain(hint);
    expect(codexMarketError(`${code} secret`, "generic")).toBe("generic");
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
