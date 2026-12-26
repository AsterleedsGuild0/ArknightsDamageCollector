import AppKit
import Foundation
import Darwin

do {
    let arguments = Array(CommandLine.arguments.dropFirst())
    func option(_ name: String) -> String? {
        guard let index = arguments.firstIndex(of: name), index + 1 < arguments.count else { return nil }
        return arguments[index + 1]
    }
    guard let directory = option("--resources") else { throw DPSFailure.message("Missing --resources") }
    let resources = URL(fileURLWithPath: directory, isDirectory: true)
    let collector = option("--collector").map { URL(fileURLWithPath: $0) }
    if arguments.contains("--check-package") {
        _ = try ExistingRuntime.validatePackage(resources: resources, collector: collector)
        _ = try OverlayConfiguration(data: Data(contentsOf: resources.appendingPathComponent("overlay-defaults.json")))
        print("Package runtime verified without changes."); exit(0)
    }
    if arguments.contains("--check-existing") {
        _ = try ExistingRuntime.validate(resources: resources, collector: collector)
        print("Existing runtime verified without changes."); exit(0)
    }
    if let path = option("--output-dir") { try checked(path.hasPrefix("/"), "Capture directory must be absolute") }
    let captures = option("--output-dir").map { URL(fileURLWithPath: $0, isDirectory: true) }
        ?? supportRoot.appendingPathComponent("Captures")
    let instance = try InstanceLock(path: supportRoot.appendingPathComponent("app.lock"))
    let names = LiveNames(tableURL: option("--operators").map { URL(fileURLWithPath: $0) },
                          language: option("--lang") ?? "en")
    let application = NSApplication.shared
    application.setActivationPolicy(.accessory)
    let writer = LiveWriter()
    weak var observedSession: LiveSession?
    let overlay = try NativeOverlay(resources: resources, language: names.language, locateGame: {
        OverlayGameWindow.find(runtime: observedSession?.runtime)
    }, onLayout: writer.layout)
    let session = LiveSession(resources: resources, collector: collector, captureDirectory: captures, names: names) { value in
        writer.send(value); overlay.accept(value)
    }
    observedSession = session
    session.onClosed = {
        overlay.close()
        writer.finish(timeout: 0.5)
        withExtendedLifetime(instance) {}
        exit(0)
    }
    writer.failed = { session.close() }
    signal(SIGPIPE, SIG_IGN)
    signal(SIGTERM, SIG_IGN); signal(SIGINT, SIG_IGN)
    let term = DispatchSource.makeSignalSource(signal: SIGTERM, queue: .main)
    let interrupt = DispatchSource.makeSignalSource(signal: SIGINT, queue: .main)
    term.setEventHandler { session.close() }; term.resume()
    interrupt.setEventHandler { session.close() }; interrupt.resume()
    // Commands and bounded JSON from the owning GUI are never interpreted as shell input.
    DispatchQueue.global(qos: .utility).async {
        var pending = Data()
        while true {
            let chunk = FileHandle.standardInput.availableData
            if chunk.isEmpty { break }
            pending.append(chunk)
            if pending.count > 256 * 1024 { break }
            while let newline = pending.firstIndex(of: 10) {
                var command = String(data: pending.prefix(upTo: newline), encoding: .utf8) ?? ""
                if command.hasSuffix("\r") { command.removeLast() }
                pending.removeSubrange(...newline)
                DispatchQueue.main.async {
                    switch command {
                    case "pause": session.pause()
                    case "resume": session.resume()
                    case "show-game": session.showGame()
                    case "lang en": session.setLanguage("en"); overlay.language("en")
                    case "lang zh-CN": session.setLanguage("zh-CN"); overlay.language("zh-CN")
                    case "edit on": overlay.edit(true)
                    case "edit off": overlay.edit(false)
                    case "quit": session.close()
                    default:
                        if command.hasPrefix("config "), let data = command.dropFirst(7).data(using: .utf8),
                           let config = try? JSONSerialization.jsonObject(with: data) as? [String: Any] {
                            overlay.configure(config)
                        } else if command.hasPrefix("update "), let data = command.dropFirst(7).data(using: .utf8),
                                  let update = OverlayUpdate(data: data) {
                            overlay.update(update)
                        }
                    }
                }
            }
        }
        DispatchQueue.main.async { session.close() }
    }
    session.start()
    withExtendedLifetime((instance, session, writer, overlay, term, interrupt)) { application.run() }
} catch LiveDiagnostic.invalidDefaults {
    exit(78)
} catch LiveDiagnostic.appBusy {
    // The GUI translates these startup failures even before LiveSession exists.
    exit(75)
} catch LiveDiagnostic.appLockAccess {
    exit(74)
} catch {
    fputs("\(LiveDiagnostic.consoleMessage(error))\n", stderr); exit(1)
}
