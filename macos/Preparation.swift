import Foundation
import CryptoKit
import AppKit

enum DPSFailure: LocalizedError {
    case message(String)
    var errorDescription: String? { if case .message(let text) = self { return text }; return nil }
}

let clientIdentifier = "local.arknights.damageprobe.catalyst.20261207"
let supportedMetadata = "bb5be8ee6fe7ad3621b17cc5ef990da3c3551c13e7a83af2af6c5125c1dea486"
let packageRevision = "macos-dps-3"
let supportRoot = FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Library/Application Support/ArknightsDamageCollector", isDirectory: true)

func checked(_ condition: Bool, _ message: String) throws {
    if !condition { throw DPSFailure.message(message) }
}
func readPlist(_ url: URL) throws -> [String: Any] {
    guard let object = try PropertyListSerialization.propertyList(from: Data(contentsOf: url), format: nil) as? [String: Any] else {
        throw DPSFailure.message("Invalid property list: \(url.lastPathComponent)")
    }
    return object
}
func writePlist(_ value: [String: Any], _ url: URL) throws {
    try PropertyListSerialization.data(fromPropertyList: value, format: .xml, options: 0).write(to: url, options: .atomic)
}
func hashFile(_ url: URL) throws -> String {
    let file = try FileHandle(forReadingFrom: url); defer { try? file.close() }
    var hash = SHA256()
    while let bytes = try file.read(upToCount: 1 << 20), !bytes.isEmpty { hash.update(data: bytes) }
    return hash.finalize().map { String(format: "%02x", $0) }.joined()
}

// Only trusted system tools are used. No shell interpolation and no SDK output.
@discardableResult func systemTool(_ executable: String, _ arguments: [String]) throws -> String {
    let task = Process(), pipe = Pipe()
    task.executableURL = URL(fileURLWithPath: executable); task.arguments = arguments
    task.standardOutput = pipe; task.standardError = pipe; task.standardInput = FileHandle.nullDevice
    try task.run()
    let data = pipe.fileHandleForReading.readDataToEndOfFile(); task.waitUntilExit()
    let text = String(decoding: data.suffix(8192), as: UTF8.self)
    try checked(task.terminationStatus == 0, "\(URL(fileURLWithPath: executable).lastPathComponent) failed (\(task.terminationStatus)): \(text)")
    return text
}

extension Data {
    func u32(_ offset: Int) throws -> UInt32 {
        try checked(offset >= 0 && offset + 4 <= count, "Truncated Mach-O header")
        return (0..<4).reduce(UInt32(0)) { $0 | UInt32(self[offset+$1]) << UInt32(8*$1) }
    }
    func u64(_ offset: Int) throws -> UInt64 { UInt64(try u32(offset)) | UInt64(try u32(offset+4)) << 32 }
    mutating func set32(_ offset: Int, _ value: UInt32) {
        for n in 0..<4 { self[offset+n] = UInt8(truncatingIfNeeded: value >> (8*n)) }
    }
}

// Convert platform load commands without changing executable instructions.
// This replaces vtool at installation time, so users do not need Xcode/CLT.
func catalystImage(_ original: Data) throws -> Data {
    try checked(try original.u32(0) == 0xfeedfacf && original.u32(4) == 0x0100000c, "Only thin ARM64 frameworks are supported")
    let count = Int(try original.u32(16)), size = Int(try original.u32(20))
    try checked(count > 0 && count < 4096 && size <= original.count-32, "Invalid Mach-O load commands")
    var offset = 32, commands = Data(), firstSection = original.count, platformCount = 0
    for _ in 0..<count {
        let command = try original.u32(offset), length = Int(try original.u32(offset+4))
        try checked(length >= 8 && offset+length <= 32+size, "Invalid Mach-O command size")
        var bytes = original.subdata(in: offset..<offset+length)
        if command == 0x2c { try checked(length >= 24 && original.u32(offset+16) == 0, "Encrypted frameworks are not supported") }
        if command == 0x19 {
            let sections = Int(try original.u32(offset+64))
            try checked(length >= 72 + sections*80, "Invalid section table")
            for n in 0..<sections {
                let section = offset+72+n*80, position = Int(try original.u32(section+48))
                let length = try original.u64(section+40)
                if position > 0 && length > 0 { firstSection = min(firstSection, position) }
            }
        }
        if command == 0x32 {
            try checked(length >= 24, "Invalid platform command")
            bytes.set32(8, 6); bytes.set32(12, 0x000d0100); bytes.set32(16, 0x001a0100)
            platformCount += 1
        } else if command == 0x25 {
            bytes = Data(repeating: 0, count: 24)
            bytes.set32(0, 0x32); bytes.set32(4, 24); bytes.set32(8, 6)
            bytes.set32(12, 0x000d0100); bytes.set32(16, 0x001a0100)
            platformCount += 1
        }
        commands.append(bytes); offset += length
    }
    try checked(offset == 32+size && platformCount == 1, "Unsupported platform command layout")
    try checked(32+commands.count <= firstSection && firstSection <= original.count, "Not enough Mach-O header space")
    var output = original
    output.replaceSubrange(32..<32+commands.count, with: commands)
    if commands.count < size { output.replaceSubrange(32+commands.count..<32+size, with: Data(repeating: 0, count: size-commands.count)) }
    output.set32(20, UInt32(commands.count))
    try checked(output[firstSection...] == original[firstSection...], "Executable instructions changed")
    return output
}

final class Preparation {
    let source: URL
    let destination: URL
    let resources: URL
    let documents: URL
    let payload: URL
    let fm = FileManager.default

    init(source: URL, destination: URL = supportRoot.appendingPathComponent("Game/ArknightsDamage.app"), payload: URL,
         resources: URL? = nil, documents: URL? = nil) {
        self.source = source.resolvingSymlinksInPath(); self.destination = destination; self.payload = payload
        self.resources = resources ?? fm.homeDirectoryForCurrentUser.appendingPathComponent("Library/Containers/com.hypergryph.arknights/Data/Documents/Bundles")
        self.documents = documents ?? fm.homeDirectoryForCurrentUser.appendingPathComponent("Library/Containers/\(clientIdentifier)/Data/Documents")
    }
    static func locateSource() throws -> URL {
        let outer = URL(fileURLWithPath: "/Applications/明日方舟.app")
        let wrapped = outer.appendingPathComponent("Wrapper/Arknights.app")
        let source = FileManager.default.fileExists(atPath: wrapped.appendingPathComponent("Info.plist").path) ? wrapped : outer
        try checked(FileManager.default.fileExists(atPath: source.appendingPathComponent("Info.plist").path), "未找到官方客户端，请先从 Mac App Store 安装明日方舟。")
        return source
    }
    func prepare(progress: @escaping (String) -> Void) throws -> URL {
        let lock = try InstanceLock(path: supportRoot.appendingPathComponent("prepare.lock"))
        defer { withExtendedLifetime(lock) {} }
        let info = try readPlist(source.appendingPathComponent("Info.plist"))
        try checked(info["CFBundleIdentifier"] as? String == "com.hypergryph.arknights" && info["CFBundleShortVersionString"] as? String == "2.8.01", "目前支持官方客户端 2.8.01；其他版本需要重新校验布局。")
        progress("校验本机游戏版本…")
        try checked(try hashFile(source.appendingPathComponent("Data/Managed/Metadata/global-metadata.dat")) == supportedMetadata, "游戏数据版本不匹配，已停止准备。")
        try checked(fm.fileExists(atPath: resources.appendingPathComponent("persistent_res_list.json").path), "请先在官方客户端完成资源下载。")
        let hot = try JSONSerialization.jsonObject(with: Data(contentsOf: resources.appendingPathComponent("hot_update_list.json"))) as? [String: Any]
        guard let manifest = hot?["manifestName"] as? String, safeRelative(manifest), !manifest.contains("/") else {
            throw DPSFailure.message("Invalid game resource manifest")
        }
        if let ready = try? readPlist(destination.appendingPathComponent("Info.plist")), ready["DPSPackageRevision"] as? String == packageRevision,
           ready["DamageProbeDataBundlePath"] as? String == source.path {
            try systemTool("/usr/bin/codesign", ["--verify", "--deep", "--strict", destination.path])
            try prepareResources(progress: progress, manifest: manifest)
            return destination
        }
        try checked(NSRunningApplication.runningApplications(withBundleIdentifier: clientIdentifier).isEmpty, "请先关闭正在运行的隔离客户端，再更新。")
        try fm.createDirectory(at: destination.deletingLastPathComponent(), withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        let staging = destination.deletingLastPathComponent().appendingPathComponent(".prepare-\(UUID().uuidString).app")
        try fm.createDirectory(at: staging, withIntermediateDirectories: false)
        var committed = false
        defer { if !committed { try? fm.removeItem(at: staging) } }
        progress("准备独立客户端，共用原游戏资源…")
        let excluded: Set<String> = ["Data", "Arknights", "_CodeSignature", "SC_Info", "embedded.mobileprovision", "PlugIns"]
        for item in try fm.contentsOfDirectory(at: source, includingPropertiesForKeys: [.isSymbolicLinkKey]) {
            if excluded.contains(item.lastPathComponent) { continue }
            try checked(try item.resourceValues(forKeys: [.isSymbolicLinkKey]).isSymbolicLink != true, "Unexpected link in source bundle")
            try fm.copyItem(at: item, to: staging.appendingPathComponent(item.lastPathComponent))
        }
        var adapted = info
        adapted["CFBundleIdentifier"] = clientIdentifier
        adapted["CFBundleName"] = "Arknights DPS Client"
        adapted["CFBundleDisplayName"] = "明日方舟 DPS 客户端"
        adapted["CFBundleSupportedPlatforms"] = ["MacOSX"]
        adapted["LSMinimumSystemVersion"] = "13.0"
        adapted["NSHighResolutionCapable"] = true
        adapted["UIApplicationSupportsIndirectInputEvents"] = false
        adapted["DamageProbeDataBundlePath"] = source.path
        adapted["DamageProbeSharedResourceRoot"] = resources.path
        adapted["DPSPackageRevision"] = packageRevision
        adapted["DamageProbeResourceManifest"] = manifest
        adapted["NSAppDataUsageDescription"] = "只读使用本机已下载的明日方舟资源，账号和设置使用独立容器。"
        for key in ["LSRequiresIPhoneOS", "MinimumOSVersion", "CFBundleURLTypes"] { adapted.removeValue(forKey: key) }
        try writePlist(adapted, staging.appendingPathComponent("Info.plist"))
        for language in try fm.contentsOfDirectory(at: staging, includingPropertiesForKeys: nil) where language.pathExtension == "lproj" {
            let localized = language.appendingPathComponent("InfoPlist.strings")
            if var strings = try? readPlist(localized) {
                strings["CFBundleName"] = "明日方舟 DPS 客户端"; strings["CFBundleDisplayName"] = "明日方舟 DPS 客户端"
                try writePlist(strings, localized)
            }
        }
        progress("自动签名…")
        let frameworks = staging.appendingPathComponent("Frameworks")
        for framework in try fm.contentsOfDirectory(at: frameworks, includingPropertiesForKeys: nil) where framework.pathExtension == "framework" {
            let binary = framework.appendingPathComponent(framework.deletingPathExtension().lastPathComponent)
            try catalystImage(Data(contentsOf: binary)).write(to: binary, options: .atomic)
            try fm.setAttributes([.posixPermissions: 0o755], ofItemAtPath: binary.path)
            try systemTool("/usr/bin/codesign", ["--force", "--sign", "-", "--timestamp=none", framework.path])
        }
        for (name, relative) in [("GameLauncher", "Arknights"), ("libDamageResourceView.dylib", "Frameworks/libDamageResourceView.dylib")] {
            let target = staging.appendingPathComponent(relative)
            if fm.fileExists(atPath: target.path) { try fm.removeItem(at: target) }
            try fm.copyItem(at: payload.appendingPathComponent(name), to: target)
        }
        let entitlements: [String: Any] = [
            "com.apple.security.app-sandbox": true, "com.apple.security.get-task-allow": true,
            "com.apple.security.network.client": true,
            "com.apple.security.temporary-exception.files.absolute-path.read-only": [source.path + "/"],
            "com.apple.security.temporary-exception.files.home-relative-path.read-only": ["/Library/Containers/com.hypergryph.arknights/Data/Documents/Bundles/"]
        ]
        let entitlementFile = staging.deletingLastPathComponent().appendingPathComponent(".entitlements-\(UUID().uuidString).plist")
        try writePlist(entitlements, entitlementFile); defer { try? fm.removeItem(at: entitlementFile) }
        try systemTool("/usr/bin/codesign", ["--force", "--sign", "-", "--timestamp=none", "--entitlements", entitlementFile.path, staging.path])
        try systemTool("/usr/bin/codesign", ["--verify", "--deep", "--strict", staging.path])
        try prepareResources(progress: progress, manifest: manifest)
        if fm.fileExists(atPath: destination.path) {
            let backup = destination.deletingLastPathComponent().appendingPathComponent("Previous-\(UUID().uuidString).app")
            try fm.moveItem(at: destination, to: backup)
            do { try fm.moveItem(at: staging, to: destination) }
            catch { try? fm.moveItem(at: backup, to: destination); throw error }
        } else { try fm.moveItem(at: staging, to: destination) }
        committed = true
        return destination
    }
    func prepareResources(progress: (String) -> Void, manifest: String) throws {
        try checked(safeRelative(manifest) && !manifest.contains("/"), "Invalid resource manifest path")
        let target = documents.appendingPathComponent("Bundles")
        if fm.fileExists(atPath: target.path) {
            try checked(try target.resourceValues(forKeys: [.isSymbolicLinkKey]).isSymbolicLink != true, "The private resource directory must not be a symlink")
        }
        let persistent = target.appendingPathComponent("persistent_res_list.json")
        if fm.fileExists(atPath: persistent.path) {
            try checked(try persistent.resourceValues(forKeys: [.isSymbolicLinkKey]).isSymbolicLink != true, "The private resource manifest must be a separate file")
            return
        }
        try checked(!fm.fileExists(atPath: target.path), "隔离资源目录不完整，请保留现场并检查。")
        try fm.createDirectory(at: documents, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        let staging = documents.appendingPathComponent("Bundles.prepare-\(UUID().uuidString)")
        try fm.createDirectory(at: staging, withIntermediateDirectories: false)
        defer { try? fm.removeItem(at: staging) }
        let object = try JSONSerialization.jsonObject(with: Data(contentsOf: resources.appendingPathComponent("persistent_res_list.json"))) as? [String: Any]
        guard let entries = object?["abInfos"] as? [[String: Any]] else { throw DPSFailure.message("Invalid resource list") }
        let names = Set(try entries.map { item -> String in
            guard let name = item["name"] as? String, safeRelative(name) else { throw DPSFailure.message("Invalid resource name") }; return name
        })
        try checked(names.count > 0 && names.count <= 100000, "Resource count exceeds bound")
        let enumerationRoot = resources.resolvingSymlinksInPath().standardizedFileURL
        let prefix = enumerationRoot.path.hasSuffix("/") ? enumerationRoot.path : enumerationRoot.path + "/"
        guard let enumerator = fm.enumerator(at: enumerationRoot, includingPropertiesForKeys: [.isRegularFileKey, .isSymbolicLinkKey]) else { throw DPSFailure.message("Cannot enumerate resources") }
        for case let item as URL in enumerator {
            let values = try item.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey])
            try checked(values.isSymbolicLink != true, "Unexpected original resource symlink")
            if values.isRegularFile != true { continue }
            // Enumeration may return /private/var while the input URL uses
            // /var. Normalize both before deriving a relative path.
            let itemPath = item.standardizedFileURL.path
            try checked(itemPath.hasPrefix(prefix), "Resource escaped its source directory")
            let relative = String(itemPath.dropFirst(prefix.count))
            try checked(safeRelative(relative), "Invalid resource path")
            let link = staging.appendingPathComponent(relative)
            try fm.createDirectory(at: link.deletingLastPathComponent(), withIntermediateDirectories: true)
            if names.contains(relative) && relative != manifest {
                try fm.createSymbolicLink(at: link, withDestinationURL: resources.appendingPathComponent(relative))
            } else { try fm.copyItem(at: item, to: link) }
        }
        try fm.moveItem(at: staging, to: target)
        progress("资源就绪，无需重复下载。")
    }
}

func safeRelative(_ path: String) -> Bool {
    !path.isEmpty && !path.hasPrefix("/") && !path.contains("\0") &&
    path.split(separator: "/", omittingEmptySubsequences: false).allSatisfy { !$0.isEmpty && $0 != "." && $0 != ".." }
}
