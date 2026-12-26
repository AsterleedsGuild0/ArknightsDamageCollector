import Foundation

struct UITestFailure: Error, LocalizedError {
    let message: String
    var errorDescription: String? { message }
}

func checked(_ condition: Bool, _ message: String) throws {
    if !condition { throw UITestFailure(message: message) }
}

// This test target never links the client preparation or memory-reader code.
let supportRoot = FileManager.default.temporaryDirectory
    .appendingPathComponent("arknights-ui-test-\(UUID().uuidString)")
let clientIdentifier = "local.arknights.ui-test.\(UUID().uuidString)"

struct ExistingRuntime {
    static var attempts = 0
    let gameURL: URL
    let collectorURL: URL
    func matches(_ url: URL) -> Bool { url == gameURL }
    static func validate(resources: URL) throws -> ExistingRuntime {
        attempts += 1
        throw UITestFailure(message: "UI tests must not access a real game client")
    }
}
