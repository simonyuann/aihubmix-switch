import AppKit
import Foundation

@main
enum AIHub {
    struct Result: Encodable {
        let status: String
        let pid: Int32
        init(_ status: String, _ pid: Int32 = 0) {
            self.status = status
            self.pid = pid
        }
    }

    static func main() async throws {
        let result = await run(Array(CommandLine.arguments.dropFirst()))
        FileHandle.standardOutput.write(try JSONEncoder().encode(result))
    }

    static func run(_ args: [String]) async -> Result {
        guard args.count >= 2, ["--launch", "--restart", "--check"].contains(args[0]),
              let install = try? CodexDiscovery().buildInstall(
                  bundleURL: URL(fileURLWithPath: args[1]), kind: "AIHub"),
              install.bundleIdentifier == "com.openai.codex" else { return Result("invalid") }
        let service = DarwinProcessService()
        let others = NSRunningApplication.runningApplications(withBundleIdentifier: "com.openai.codex")
        guard others.allSatisfy({
            $0.bundleURL?.resolvingSymlinksInPath().path == install.bundleURL.resolvingSymlinksInPath().path
        }) else { return Result("unverified") }
        let scan = service.scan(install: install)
        guard scan.unverifiedCandidatePIDs.isEmpty else { return Result("unverified") }
        if args[0] == "--check" { return Result(scan.verified.isEmpty ? "ready" : "confirm") }
        if !scan.verified.isEmpty {
            guard args[0] == "--restart" else { return Result("confirm") }
            let report = await ShutdownCoordinator(processService: service).shutdown(install: install)
            guard report.success else { return Result("busy") }
            await SystemSleeper().sleep(seconds: 0.75)
        }
        guard service.scan(install: install).totalPotentialCount == 0 else { return Result("busy") }
        do {
            let pid = try await AppLauncher(processService: service).launch(
                install: install, arguments: Array(args.dropFirst(2)))
            // AppLauncher already verified the new main executable. For a language
            // launch the host checks its renderer, even on another Space.
            if args.dropFirst(2).contains(where: { $0.hasPrefix("--lang=") }) {
                return Result("started", pid)
            }
            for _ in 0..<100 {
                guard let app = NSRunningApplication(processIdentifier: pid) else {
                    await SystemSleeper().sleep(seconds: 0.15)
                    continue
                }
                guard !app.isTerminated else { return Result("exited") }
                if app.isFinishedLaunching && hasWindow(pid) {
                    await SystemSleeper().sleep(seconds: 0.35)
                    if !app.isTerminated && hasWindow(pid) { return Result("started", pid) }
                }
                await SystemSleeper().sleep(seconds: 0.15)
            }
            return Result("no_window")
        } catch AppLauncher.LaunchError.mainProcessTimeout {
            return Result("no_process")
        } catch {
            return Result("failed")
        }
    }

    static func hasWindow(_ pid: Int32) -> Bool {
        let windows = CGWindowListCopyWindowInfo([.optionAll, .excludeDesktopElements], kCGNullWindowID)
            as? [[String: Any]] ?? []
        return windows.contains {
            ($0[kCGWindowOwnerPID as String] as? Int32) == pid &&
            ($0[kCGWindowLayer as String] as? Int) == 0 &&
            ($0[kCGWindowIsOnscreen as String] as? Bool) == true
        }
    }
}
