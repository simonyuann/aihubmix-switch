using System;
using System.IO;
using CodexZhLauncher;

internal static class LauncherTests
{
    static CodexProcessScan Scan(bool visible, long start)
    {
        var result = new CodexProcessScan();
        result.Verified.Add(new CodexProcessInfo {
            Id = 42, HasMainWindow = visible, StartTimeUtcTicks = start
        });
        return result;
    }

    static void Expect(string expected, Func<int, CodexProcessScan> scan, uint requested = 0)
    {
        int elapsed = 0;
        var report = AIHub.WaitForWindow(() => scan(elapsed), ms => elapsed += ms, requested);
        var status = (string)report.GetType().GetProperty("status").GetValue(report, null);
        if (status != expected) throw new Exception("Expected " + expected + ", got " + status);
    }

    static void VerifyStoreActivation()
    {
        string root = Path.Combine(Path.GetTempPath(), "OpenAI.Codex_" + Guid.NewGuid().ToString("N"));
        const string appId = "OpenAI.Codex_fixture!App";
        var install = AIHub.ResolveInstall(root, appId);
        if (install == null || !install.IsValid || !install.IsStorePackage || install.AppUserModelId != appId)
            throw new Exception("A package identity must work without a readable EXE.");
        if (AIHub.ResolveInstall(root, null) != null || AIHub.ResolveInstall("", appId) != null)
            throw new Exception("Invalid installation accepted.");
        if (!CodexProcessManager.IsPathOwnedByInstall(install, Path.Combine(root, "app", "ChatGPT.exe")) ||
            !CodexProcessManager.IsPathOwnedByInstall(install, Path.Combine(root, "Codex.exe")) ||
            CodexProcessManager.IsPathOwnedByInstall(install, Path.Combine(root + "-copy", "Codex.exe")) ||
            CodexProcessManager.IsPathOwnedByInstall(install, Path.Combine(root, "app", "resources", "codex.exe")) ||
            CodexProcessManager.IsPathOwnedByInstall(install, Path.Combine(root, "..", "Codex.exe")))
            throw new Exception("Package process ownership mismatch.");
        int activations = 0;
        var started = AIHub.Activate(install, new[] { "--lang=zh-CN" }, (target, arguments) => {
            activations++;
            if (target.AppUserModelId != appId || arguments != "--lang=zh-CN")
                throw new Exception("Wrong activation target or arguments.");
            return 42u;
        });
        if (activations != 1 || (uint)started.GetType().GetProperty("pid").GetValue(started, null) != 42)
            throw new Exception("Use the process returned by Store activation exactly once.");
        var failed = AIHub.Activate(install, new string[0], (target, arguments) => 0u);
        if ((string)failed.GetType().GetProperty("status").GetValue(failed, null) != "failed")
            throw new Exception("A missing PID cannot confirm activation.");
    }

    static void Main()
    {
        VerifyStoreActivation();
        Expect("started", ms => ms < 4000 ? new CodexProcessScan() : Scan(true, 1));
        Expect("exited", ms => ms < 500 ? Scan(false, 1) : new CodexProcessScan());
        Expect("no_process", ms => new CodexProcessScan());
        Expect("no_window", ms => Scan(false, 1));
        Expect("started", ms => Scan(false, 1), 42);
        Expect("no_window", ms => Scan(false, 1), 43);
        Expect("no_window", ms => Scan(false, ms), 42);
        // A recycled PID must not count as two sightings of the same window.
        Expect("no_window", ms => Scan(true, ms));
    }
}
