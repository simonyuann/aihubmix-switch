import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { DatabaseUpgrade } from "@/components/DatabaseUpgrade";
import { emitTauriEvent } from "../msw/tauriMocks";

const invoke = vi.hoisted(() => vi.fn<(command: string) => Promise<unknown>>());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

function renderRecovery() {
  render(
    <DatabaseUpgrade
      payload={{
        kind: "db_version_too_new",
        db_version: 31,
        supported_version: 24,
      }}
    />,
  );
}

const button = (name: string) => screen.getByRole("button", { name });

function holdNextCommand() {
  let finish!: (result: boolean) => void;
  invoke.mockReturnValueOnce(
    new Promise<boolean>((resolve) => {
      finish = resolve;
    }),
  );
  return finish;
}

describe("DatabaseUpgrade without a login session", () => {
  beforeEach(() => {
    // Keep the real settings API and reject commands outside recovery.
    invoke.mockReset().mockImplementation(async (command) => {
      switch (command) {
        case "check_app_update_available":
          return "1.3.0";
        case "is_portable_mode":
          return false;
        case "check_for_updates":
        case "open_app_config_folder":
        case "install_update_and_restart":
          return true;
        default:
          throw new Error("AUTH_REQUIRED");
      }
    });
  });

  it("offers the fixed release page alongside an available update", async () => {
    renderRecovery();
    await screen.findByText(/发现新版本 v1\.3\.0/);
    expect(button("升级应用")).toBeEnabled();
    await userEvent.click(button("打开发布页"));
    await userEvent.click(button("打开配置目录"));
    expect(invoke.mock.calls).toEqual([
      ["check_app_update_available"],
      ["is_portable_mode"],
      ["check_for_updates"],
      ["open_app_config_folder"],
    ]);
  });

  it("allows manual download before any install attempt if the check fails", async () => {
    invoke.mockRejectedValueOnce("offline");
    renderRecovery();
    await screen.findByRole("button", { name: "升级应用" });
    await userEvent.click(button("打开发布页"));
    expect(invoke.mock.calls).toEqual([
      ["check_app_update_available"],
      ["is_portable_mode"],
      ["check_for_updates"],
    ]);
  });

  it("directs portable installs to the official page without offering auto-install", async () => {
    invoke.mockResolvedValueOnce("1.3.0").mockResolvedValueOnce(true);
    renderRecovery();
    await screen.findByText("当前为便携版，更新需手动下载。");
    expect(screen.queryByRole("button", { name: "升级应用" })).toBeNull();
    await userEvent.click(button("打开发布页"));
    expect(invoke).toHaveBeenLastCalledWith("check_for_updates");
    expect(invoke).not.toHaveBeenCalledWith("install_update_and_restart");
  });

  it("keeps the incompatibility warning and release page when already current", async () => {
    invoke.mockResolvedValueOnce(null);
    renderRecovery();
    await screen.findByText("升级也无法解决");
    expect(screen.queryByRole("button", { name: "升级应用" })).toBeNull();
    await userEvent.click(button("打开发布页"));
    expect(invoke.mock.calls).toEqual([
      ["check_app_update_available"],
      ["is_portable_mode"],
      ["check_for_updates"],
    ]);
  });

  it("reports failed opens without hiding the install error or blocking retry", async () => {
    renderRecovery();
    const upgrade = await screen.findByRole("button", { name: "升级应用" });
    invoke.mockRejectedValueOnce("download failed");
    await userEvent.click(upgrade);
    await screen.findByText("download failed");

    invoke.mockRejectedValueOnce(new Error("browser unavailable"));
    await userEvent.click(button("打开发布页"));
    await screen.findByText("无法打开官方下载页面。");
    invoke.mockRejectedValueOnce("folder unavailable");
    await userEvent.click(button("打开配置目录"));
    await screen.findByText("打开文件夹失败");
    expect(screen.getByText("download failed")).toBeInTheDocument();

    await userEvent.click(button("重试升级"));
    await screen.findByText("正在准备更新…");
    expect(screen.queryByText("download failed")).toBeNull();
    expect(screen.queryByText("打开文件夹失败")).toBeNull();
    expect(invoke.mock.calls).toEqual([
      ["check_app_update_available"],
      ["is_portable_mode"],
      ["install_update_and_restart"],
      ["check_for_updates"],
      ["open_app_config_folder"],
      ["install_update_and_restart"],
    ]);
  });

  it.each(["打开发布页", "打开配置目录"])(
    "holds installation while %s is pending",
    async (name) => {
      renderRecovery();
      const upgrade = await screen.findByRole("button", { name: "升级应用" });
      const finish = holdNextCommand();
      await userEvent.click(button(name));
      expect(upgrade).toBeDisabled();
      await act(async () => finish(true));
      expect(upgrade).toBeEnabled();
    },
  );

  it("blocks concurrent opens during download and handles a withdrawn update", async () => {
    renderRecovery();
    const upgrade = await screen.findByRole("button", { name: "升级应用" });
    const finish = holdNextCommand();
    await userEvent.click(upgrade);
    expect(invoke).toHaveBeenLastCalledWith("install_update_and_restart");
    act(() => {
      emitTauriEvent("update-download-progress", { downloaded: 1, total: 4 });
    });
    expect(screen.getByText("25%")).toBeInTheDocument();
    expect(button("打开发布页")).toBeDisabled();
    expect(button("打开配置目录")).toBeDisabled();
    expect(button("退出")).toBeDisabled();

    await act(async () => finish(false));
    expect(screen.getByText("升级也无法解决")).toBeInTheDocument();
    expect(button("打开发布页")).toBeEnabled();
    expect(button("打开配置目录")).toBeEnabled();
  });
});
