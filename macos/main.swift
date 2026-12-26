import AppKit
import Foundation

do {
    if CommandLine.arguments.contains("--self-test") {
        try runLiveTests(); exit(0)
    }
    if CommandLine.arguments.contains("--check-existing") {
        let runtime = try ExistingRuntime.validate(resources: Bundle.main.resourceURL!)
        print("Existing client and collector verified: \(runtime.gameURL.path)"); exit(0)
    }
    if CommandLine.arguments.contains("--prepare-only") {
        throw DPSFailure.message("Client preparation is not included. This build reuses the existing client only.")
    }
    let lock = try InstanceLock(path: supportRoot.appendingPathComponent("app.lock"))
    defer { withExtendedLifetime(lock) {} }
    let application = NSApplication.shared
    let delegate = DPSApp(); application.delegate = delegate
    withExtendedLifetime(delegate) { application.run() }
} catch {
    fputs("\(LiveDiagnostic.consoleMessage(error))\n", stderr); exit(1)
}
