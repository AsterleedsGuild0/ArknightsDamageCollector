import Foundation
import CryptoKit

enum DPSFailure: LocalizedError {
    case message(String)
    var errorDescription: String? { if case .message(let text) = self { return text }; return nil }
}

let clientIdentifier = "local.arknights.damageprobe.catalyst.20261207"
let supportedClientVersion = "2.8.01"
let supportedMetadataSHA256 = "bb5be8ee6fe7ad3621b17cc5ef990da3c3551c13e7a83af2af6c5125c1dea486"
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
    let launcherSHA256: String?
    let metadataSHA256: String?
    let collectorSHA256: String
}

private func isRegularNonSymlinkFile(_ url: URL) -> Bool {
    guard let values = try? url.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey]) else {
        return false
    }
    return values.isRegularFile == true && values.isSymbolicLink != true
}

private func verifyCodeSignature(_ url: URL, deep: Bool) throws {
    let process = Process()
    process.executableURL = URL(fileURLWithPath: "/usr/bin/codesign")
    process.arguments = deep ? ["--verify", "--deep", "--strict", url.path] : ["--verify", "--strict", url.path]
    process.standardInput = FileHandle.nullDevice
    process.standardOutput = FileHandle.nullDevice
    process.standardError = FileHandle.nullDevice
    try process.run(); process.waitUntilExit()
    try checked(process.terminationStatus == 0, .signature)
}

// This target only validates and opens an already installed private copy.
// Client preparation, signing and resource migration are deliberately not linked.
struct ExistingRuntime {
    let gameURL: URL
    let collectorURL: URL

    func matches(_ url: URL) -> Bool {
        url.resolvingSymlinksInPath().standardizedFileURL == gameURL.resolvingSymlinksInPath().standardizedFileURL
    }

    static func resolveCollector(resources: URL, explicit: URL? = nil) -> URL {
        if let explicit {
            return explicit
        }
        let fm = FileManager.default
        if let executable = Bundle.main.executableURL {
            let sibling = executable.resolvingSymlinksInPath()
                .deletingLastPathComponent()
                .appendingPathComponent("DamageCollector")
            if fm.fileExists(atPath: sibling.path) {
                return sibling
            }
        }
        let macosSibling = resources.standardizedFileURL
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("MacOS/DamageCollector")
        if fm.fileExists(atPath: macosSibling.path) {
            return macosSibling
        }
        let directMacOS = resources.standardizedFileURL
            .deletingLastPathComponent()
            .appendingPathComponent("MacOS/DamageCollector")
        if fm.fileExists(atPath: directMacOS.path) {
            return directMacOS
        }
        return resources.appendingPathComponent("Payload/DamageCollector")
    }

    static func validatePackage(resources: URL, collector explicitCollector: URL? = nil) throws -> (RuntimeManifest, URL) {
        let manifest = try JSONDecoder().decode(RuntimeManifest.self,
            from: Data(contentsOf: resources.appendingPathComponent("existing-runtime.json")))
        try checked(manifest.clientIdentifier == clientIdentifier, .clientIdentifier)
        try checked(manifest.clientVersion == supportedClientVersion, .clientVersion)
        if let metadata = manifest.metadataSHA256, !metadata.isEmpty {
            try checked(metadata == supportedMetadataSHA256, .clientVersion)
        }
        let collector = resolveCollector(resources: resources, explicit: explicitCollector)
        try checked(isRegularNonSymlinkFile(collector), .collectorChanged)
        try checked(try hashFile(collector) == manifest.collectorSHA256, .collectorChanged)
        try verifyCodeSignature(collector, deep: false)
        return (manifest, collector)
    }

    static func validate(resources: URL, collector explicitCollector: URL? = nil) throws -> ExistingRuntime {
        let (manifest, collector) = try validatePackage(resources: resources, collector: explicitCollector)
        let game = supportRoot.appendingPathComponent("Game/ArknightsDamage.app")
        try checked(FileManager.default.fileExists(atPath: game.path), .missingClient)
        try checked(game.resolvingSymlinksInPath().standardizedFileURL == game.standardizedFileURL,
                    .clientPath)
        let plist = try PropertyListSerialization.propertyList(
            from: Data(contentsOf: game.appendingPathComponent("Info.plist")),
            format: nil
        ) as? [String: Any]
        try checked(plist?["CFBundleIdentifier"] as? String == clientIdentifier, .clientIdentifier)
        try checked(plist?["CFBundleShortVersionString"] as? String == manifest.clientVersion,
                    .clientVersion)
        let launcher = game.appendingPathComponent("Arknights")
        try checked(isRegularNonSymlinkFile(launcher) &&
                    launcher.resolvingSymlinksInPath().standardizedFileURL == launcher.standardizedFileURL,
                    .clientChanged)
        if let expectedLauncher = manifest.launcherSHA256, !expectedLauncher.isEmpty {
            try checked(try hashFile(launcher) == expectedLauncher, .clientChanged)
        }
        let dataBundleURL: URL
        if let customPath = plist?["DamageProbeDataBundlePath"] as? String {
            try checked(customPath.hasPrefix("/"), .clientPath)
            dataBundleURL = URL(fileURLWithPath: customPath, isDirectory: true)
        } else {
            dataBundleURL = game
        }
        let metadataURL = dataBundleURL
            .appendingPathComponent("Data/Managed/Metadata/global-metadata.dat")
        let expectedMetadata = (manifest.metadataSHA256?.isEmpty == false ? manifest.metadataSHA256! : supportedMetadataSHA256)
        try checked(isRegularNonSymlinkFile(metadataURL), .clientVersion)
        try checked(try hashFile(metadataURL) == expectedMetadata, .clientVersion)
        try verifyCodeSignature(game, deep: true)
        return ExistingRuntime(gameURL: game, collectorURL: collector)
    }
}
