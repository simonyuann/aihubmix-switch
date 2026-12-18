using System;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using System.Threading;
using System.Web.Script.Serialization;

namespace CodexZhLauncher
{
    internal static class AIHub
    {
        [DllImport("kernel32.dll")]
        private static extern IntPtr GetStdHandle(int kind);

        [DllImport("kernel32.dll")]
        private static extern bool SetHandleInformation(IntPtr handle, uint mask, uint flags);

        private static void IsolateReport()
        {
            // Only this process may write the JSON report. Process.Start can
            // otherwise pass our stdout file to the desktop and its children.
            const int StdOutput = -11;
            const uint Inherit = 1;
            var output = GetStdHandle(StdOutput);
            if (output != IntPtr.Zero && output != new IntPtr(-1) &&
                !SetHandleInformation(output, Inherit, 0))
                throw new IOException("Cannot isolate launcher output");
        }

        [STAThread]
        static void Main(string[] args)
        {
            object result;
            try { result = Run(args); }
            catch (Exception error) { result = new { status = "failed", hresult = error.HResult }; }
            Console.Write(new JavaScriptSerializer().Serialize(result));
            Console.Out.Flush();
        }

        internal static CodexInstall ResolveInstall(string path, string appId)
        {
            if (String.IsNullOrWhiteSpace(path) || !Path.IsPathRooted(path)) return null;
            var fullPath = Path.GetFullPath(path);
            if (!String.IsNullOrWhiteSpace(appId))
            {
                if (String.Equals(Path.GetPathRoot(fullPath), fullPath, StringComparison.OrdinalIgnoreCase)) return null;
                return new CodexInstall { InstallLocation = fullPath, AppUserModelId = appId };
            }
            var install = new CodexInstall {
                ExecutablePath = fullPath,
                InstallLocation = Path.GetDirectoryName(fullPath)
            };
            return install.IsValid && CodexProcessManager.IsPathOwnedByInstall(install, fullPath) ? install : null;
        }

        private static object Run(string[] args)
        {
            if (args.Length < 2 || (args[0] != "--launch" && args[0] != "--restart" && args[0] != "--check"))
                return new { status = "invalid" };
            var install = ResolveInstall(args[1], Environment.GetEnvironmentVariable("AIHUB_APP_ID"));
            if (install == null) return new { status = "invalid" };
            var scan = CodexProcessManager.Scan(install);
            if (scan.UnverifiedCandidateIds.Count != 0) return new { status = "unverified" };
            if (args[0] == "--check")
                return new { status = scan.Verified.Count == 0 ? "ready" : "confirm" };
            if (scan.Verified.Count != 0)
            {
                if (args[0] != "--restart") return new { status = "confirm" };
                var report = CodexProcessManager.ShutdownAsync(install, TimeSpan.FromSeconds(5),
                    TimeSpan.FromSeconds(8), null).GetAwaiter().GetResult();
                if (!report.Success) return new { status = "busy" };
                Thread.Sleep(750);
            }
            if (CodexProcessManager.Scan(install).TotalPotentialCount != 0)
                return new { status = "busy" };

            IsolateReport();
            string pluginPath = Environment.GetEnvironmentVariable("AIHUB_PLUGIN_PATH");
            if (!install.IsStorePackage && !String.IsNullOrEmpty(pluginPath))
                Environment.SetEnvironmentVariable("PATH", pluginPath);
            return Activate(install, args.Skip(2).ToArray(), AppActivation.Launch);
        }

        internal static object Activate(CodexInstall install, string[] arguments, Func<CodexInstall, string, uint> launch)
        {
            uint requested = launch(install, String.Join(" ", arguments));
            if (requested == 0) return new { status = "failed" };
            if (install.IsStorePackage) return new { status = "started", pid = requested };
            bool localize = arguments.Any(arg => arg.StartsWith("--lang=", StringComparison.Ordinal));
            return WaitForWindow(() => CodexProcessManager.Scan(install), Thread.Sleep,
                localize ? requested : 0);
        }

        internal static object WaitForWindow(Func<CodexProcessScan> scan, Action<int> wait, uint requested = 0)
        {
            // A direct launch can start localization before the window appears.
            CodexProcessInfo previous = null;
            bool sawProcess = false;
            for (int attempt = 0; attempt < 100; attempt++)
            {
                var current = scan();
                sawProcess |= current.Verified.Count > 0;
                var window = current.Verified.FirstOrDefault(item => item.HasMainWindow);
                if (window == null && requested != 0)
                    window = current.Verified.FirstOrDefault(item => item.Id == requested);
                if (window != null && previous != null && previous.Id == window.Id &&
                    previous.StartTimeUtcTicks == window.StartTimeUtcTicks)
                    return new { status = "started", pid = window.Id };
                previous = window;
                wait(window == null ? 150 : 350);
            }
            if (!sawProcess) return new { status = "no_process" };
            return new { status = scan().TotalPotentialCount == 0
                ? "exited" : "no_window" };
        }
    }
}
