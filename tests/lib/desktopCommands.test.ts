import { invoke } from "@tauri-apps/api/core";
import { afterEach, describe, expect, it, vi } from "vitest";
import { hostApi } from "@/lib/api/host";
import { settingsApi } from "@/lib/api/settings";
import { skillsApi } from "@/lib/api/skills";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
const call = vi.mocked(invoke);
afterEach(() => {
  call.mockReset();
});

describe("desktop commands", () => {
  it("consumes the two independent migration results without a payload", async () => {
    const partial = { count: 2, error: "partial import" };
    call
      .mockResolvedValueOnce(true)
      .mockResolvedValueOnce(partial)
      .mockResolvedValueOnce(null);

    await expect(settingsApi.takeMigrationResult()).resolves.toBe(true);
    await expect(skillsApi.takeMigrationResult()).resolves.toEqual(partial);
    await expect(skillsApi.takeMigrationResult()).resolves.toBeNull();
    expect(call.mock.calls).toEqual([
      ["get_migration_result"],
      ["get_skills_migration_result"],
      ["get_skills_migration_result"],
    ]);
  });

  it("distinguishes a failed update check from an absent or withdrawn update", async () => {
    call
      .mockRejectedValueOnce("offline")
      .mockResolvedValueOnce(null)
      .mockResolvedValueOnce(false);

    await expect(settingsApi.checkAppUpdateAvailable()).rejects.toBe("offline");
    await expect(settingsApi.checkAppUpdateAvailable()).resolves.toBeNull();
    await expect(settingsApi.installUpdateAndRestart()).resolves.toBe(false);
    expect(call.mock.calls).toEqual([
      ["check_app_update_available"],
      ["check_app_update_available"],
      ["install_update_and_restart"],
    ]);
  });

  it("keeps the website guard separate from session mail links", async () => {
    const mail = "mailto:reader@example.com";
    const web = "https://example.com/releases";
    await expect(settingsApi.openExternal(mail)).rejects.toThrow("Invalid URL");
    await expect(settingsApi.openExternal("file:///tmp")).rejects.toThrow(
      "Invalid URL",
    );
    await settingsApi.openExternal(web);
    await hostApi.openExternalLink(mail);
    expect(call.mock.calls).toEqual([
      ["open_external", { url: web }],
      ["open_external", { url: mail }],
    ]);
  });

  it("passes the system theme through without resolving it in the webview", async () => {
    await hostApi.setWindowTheme("system");
    expect(call.mock.calls).toEqual([
      ["set_window_theme", { theme: "system" }],
    ]);
  });
});
