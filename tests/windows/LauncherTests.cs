using System;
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

    static void Main()
    {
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
