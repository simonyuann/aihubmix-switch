import { invoke } from "@tauri-apps/api/core";
import { afterEach, describe, expect, it, vi } from "vitest";
import { hostApi } from "@/lib/api/host";
import { piApi } from "@/lib/api/pi";
import { settingsApi } from "@/lib/api/settings";
import { skillsApi } from "@/lib/api/skills";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
const call = vi.mocked(invoke);
afterEach(() => {
  call.mockReset();
});

describe("desktop commands", () => {
  it("preserves database recovery fields and the absence of a startup error", async () => {
    const error = {
      kind: "db_version_too_new",
      db_version: 43,
      supported_version: 42,
    };
    call.mockResolvedValueOnce(error).mockResolvedValueOnce(null);
    await expect(hostApi.getInitError()).resolves.toEqual(error);
    await expect(hostApi.getInitError()).resolves.toBeNull();
    expect(call.mock.calls).toEqual([["get_init_error"], ["get_init_error"]]);
  });

  it("requests Pi by default and keeps the OMP registration separate", async () => {
    await piApi.getCurrentState();
    await piApi.getCurrentState("omp");
    expect(call.mock.calls).toEqual([
      ["get_pi_current_state"],
      ["get_omp_current_state"],
    ]);
  });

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
