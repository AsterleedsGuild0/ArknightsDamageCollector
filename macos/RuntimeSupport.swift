import Foundation
import CryptoKit

enum DPSFailure: LocalizedError {
    case message(String)
    var errorDescription: String? { if case .message(let text) = self { return text }; return nil }
}

let clientIdentifier = "local.arknights.damageprobe.catalyst.20261207"
let supportRoot = FileManager.default.homeDirectoryForCurrentUser
    .appendingPathComponent("Library/Application Support/ArknightsDamageCollector", isDirectory: true)

func checked(_ condition: Bool, _ message: String) throws {
    if !condition { throw DPSFailure.message(message) }
}

func hashFile(_ url: URL) throws -> String {
    let file = try FileHandle(forReadingFrom: url); defer { try? file.close() }
    var hash = SHA256()
    while let bytes = try file.read(upToCount: 1 << 20), !bytes.isEmpty { hash.update(data: bytes) }
    return hash.finalize().map { String(format: "%02x", $0) }.joined()
}

struct RuntimeManifest: Codable {
    let clientIdentifier: String
    let clientVersion: String
    let launcherSHA256: String
    let collectorSHA256: String
}

// This target only validates and opens an already installed private copy.
// Client preparation, signing and resource migration are deliberately not linked.
struct ExistingRuntime {
    let gameURL: URL
    let collectorURL: URL

    func matches(_ url: URL) -> Bool {
        url.resolvingSymlinksInPath().standardizedFileURL == gameURL.resolvingSymlinksInPath().standardizedFileURL
    }

    static func validate(resources: URL) throws -> ExistingRuntime {
        let manifest = try JSONDecoder().decode(RuntimeManifest.self,
            from: Data(contentsOf: resources.appendingPathComponent("existing-runtime.json")))
        let game = supportRoot.appendingPathComponent("Game/ArknightsDamage.app")
        let collector = resources.appendingPathComponent("Payload/DamageCollector")
        try checked(FileManager.default.fileExists(atPath: game.path), "未找到已验证的游戏副本；本版本不会创建或修改客户端。")
        try checked(game.resolvingSymlinksInPath().standardizedFileURL == game.standardizedFileURL,
                    "游戏副本路径发生变化，已停止启动。")
        let plist = try PropertyListSerialization.propertyList(from: Data(contentsOf: game.appendingPathComponent("Info.plist")), format: nil) as? [String: Any]
        try checked(manifest.clientIdentifier == clientIdentifier && plist?["CFBundleIdentifier"] as? String == clientIdentifier,
                    "游戏副本标识不匹配。")
        try checked(plist?["CFBundleShortVersionString"] as? String == manifest.clientVersion,
                    "游戏副本版本已变化，需要重新验证兼容性。")
        try checked(try hashFile(game.appendingPathComponent("Arknights")) == manifest.launcherSHA256,
                    "游戏副本已变化，已停止启动。")
        try checked(try hashFile(collector) == manifest.collectorSHA256, "采集器文件校验失败。")
        for url in [game, collector] {
            let process = Process()
            process.executableURL = URL(fileURLWithPath: "/usr/bin/codesign")
            process.arguments = ["--verify", "--deep", "--strict", url.path]
            process.standardInput = FileHandle.nullDevice
            process.standardOutput = FileHandle.nullDevice
            process.standardError = FileHandle.nullDevice
            try process.run(); process.waitUntilExit()
            try checked(process.terminationStatus == 0, "现有组件签名校验失败；未修改任何客户端文件。")
        }
        return ExistingRuntime(gameURL: game, collectorURL: collector)
    }
}
