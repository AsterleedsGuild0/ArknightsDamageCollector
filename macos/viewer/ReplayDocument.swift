import Foundation
import Darwin

enum ReplayError: LocalizedError {
    case invalid(String, String? = nil)
    case cancelled
    var errorDescription: String? { message(chinese: false) }

    func message(chinese: Bool) -> String {
        switch self {
        case .invalid(let english, let translated): return chinese ? translated ?? english : english
        case .cancelled: return chinese ? "已取消导入" : "Import cancelled"
        }
    }
}

struct ReplayKey: Hashable {
    let capture: String
    let stream: UInt64
    let round: UInt64
}

// Decode the published JSONL contract directly. The viewer has no process reader.
struct ReplayEntry: Codable {
    let schema_version: Int
    let source_layout: String
    let capture_id: String
    let stream_id: UInt64
    let counters_carried_forward: Bool
    let round_marker: UInt64
    let frame: UInt64
    let game_seconds: Double
    let ended: Bool
    let operators: [String: Damage]

    var key: ReplayKey { ReplayKey(capture: capture_id, stream: stream_id, round: round_marker) }
    var total: Double? { operators.isEmpty ? nil : operators.values.reduce(0) { $0 + $1.total } }
    var averageDPS: Double? { average(total) }
    func average(_ damage: Double?) -> Double? {
        guard !counters_carried_forward && game_seconds > 0 else { return nil }
        return damage.map { $0 / game_seconds }
    }

    func validate(line: Int) throws {
        func require(_ valid: Bool, _ message: String, _ translated: String) throws {
            if !valid { throw ReplayError.invalid("Line \(line): \(message)", "第 \(line) 行，\(translated)") }
        }
        try require(schema_version == 1, "unsupported schema_version (expected 1)", "仅支持 schema_version 1")
        try require(!capture_id.isEmpty && capture_id.utf8.count <= 256, "invalid capture_id", "采集编号无效")
        try require(!source_layout.isEmpty && source_layout.utf8.count <= 128, "invalid source_layout", "来源版本无效")
        try require(game_seconds.isFinite && game_seconds >= 0, "invalid game_seconds", "战斗时间无效")
        try require(!counters_carried_forward || ended, "carried counters require an ended frame", "只能在结束帧沿用计数")
        try require(operators.count <= 128, "too many operators", "干员数量过多")
        try require(operators.allSatisfy { $0.key.hasPrefix("char_") && $0.key.utf16.count <= 110 && $0.value.valid }, "invalid operator or damage value", "干员或伤害数值无效")
        try require(averageDPS?.isFinite != false, "DPS is out of range", "DPS 超出范围")
    }
}

struct ReplayGroup {
    var last: ReplayEntry
    var observations: Int
    var lastLine: Int
}

struct ReplayDocument {
    let groups: [ReplayGroup]
    let observations: Int
    let bytes: Int

    static let maximumBytes = 64 * 1024 * 1024
    static let maximumLineBytes = 64 * 1024
    static let maximumGroups = 1000

    static func load(_ url: URL, cancelled: () -> Bool = { false }) throws -> ReplayDocument {
        guard url.isFileURL else { throw ReplayError.invalid("Select a local JSONL file", "请选择本地 JSONL 文件") }
        // O_NONBLOCK prevents a selected FIFO from hanging the importer.
        let descriptor = open(url.path, O_RDONLY | O_NONBLOCK | O_CLOEXEC)
        guard descriptor >= 0 else { throw ReplayError.invalid("Cannot open the selected file (\(errno))", "无法打开所选文件（\(errno)）") }
        let input = FileHandle(fileDescriptor: descriptor, closeOnDealloc: true)
        defer { try? input.close() }
        var attributes = stat()
        guard fstat(descriptor, &attributes) == 0, (attributes.st_mode & S_IFMT) == S_IFREG else {
            throw ReplayError.invalid("Select a regular JSONL file", "请选择普通 JSONL 文件")
        }
        guard attributes.st_size <= maximumBytes else { throw ReplayError.invalid("File exceeds the 64 MiB import limit", "文件超过 64 MiB 的导入上限") }
        let decoder = JSONDecoder()
        var groups: [ReplayGroup] = [], indices: [ReplayKey: Int] = [:]
        var pending = Data(), lineNumber = 0, totalBytes = 0, count = 0

        func consume(_ data: Data) throws {
            lineNumber += 1
            guard data.count <= maximumLineBytes else { throw ReplayError.invalid("Line \(lineNumber): exceeds the 64 KiB limit", "第 \(lineNumber) 行，超过 64 KiB 上限") }
            if data.allSatisfy({ $0 == 13 || $0 == 32 || $0 == 9 }) { return }
            let entry: ReplayEntry
            do { entry = try decoder.decode(ReplayEntry.self, from: data) }
            catch { throw ReplayError.invalid("Line \(lineNumber): invalid or incomplete JSONL v1 snapshot", "第 \(lineNumber) 行，JSONL v1 快照无效或不完整") }
            try entry.validate(line: lineNumber)
            if let index = indices[entry.key] {
                let old = groups[index].last
                guard old.source_layout == entry.source_layout else {
                    throw ReplayError.invalid("Line \(lineNumber): source_layout changed inside one group", "第 \(lineNumber) 行，同一组内的来源版本发生变化")
                }
                guard entry.frame >= old.frame, entry.game_seconds >= old.game_seconds else {
                    throw ReplayError.invalid("Line \(lineNumber): clock moved backwards inside one group", "第 \(lineNumber) 行，同一组内的战斗时间倒退")
                }
                // Each line replaces a cumulative snapshot, including settlement corrections.
                groups[index].last = entry
                groups[index].observations += 1
                groups[index].lastLine = lineNumber
            } else {
                guard groups.count < maximumGroups else { throw ReplayError.invalid("File exceeds the 1000 group import limit", "记录超过 1000 组的导入上限") }
                indices[entry.key] = groups.count
                groups.append(ReplayGroup(last: entry, observations: 1, lastLine: lineNumber))
            }
            count += 1
        }

        while true {
            if cancelled() { throw ReplayError.cancelled }
            let chunk = try input.read(upToCount: 64 * 1024) ?? Data()
            if chunk.isEmpty { break }
            totalBytes += chunk.count
            guard totalBytes <= maximumBytes else { throw ReplayError.invalid("File exceeds the 64 MiB import limit", "文件超过 64 MiB 的导入上限") }
            pending.append(chunk)
            var start = pending.startIndex
            while let end = pending[start...].firstIndex(of: 10) {
                if cancelled() { throw ReplayError.cancelled }
                try consume(Data(pending[start..<end]))
                start = pending.index(after: end)
            }
            if start > pending.startIndex { pending = Data(pending[start...]) }
            guard pending.count <= maximumLineBytes else { throw ReplayError.invalid("Line \(lineNumber + 1): exceeds the 64 KiB limit", "第 \(lineNumber + 1) 行，超过 64 KiB 上限") }
        }
        // A complete final JSON object does not require a trailing newline.
        if !pending.isEmpty { try consume(pending) }
        guard !groups.isEmpty else { throw ReplayError.invalid("The file contains no JSONL v1 snapshots", "文件中没有 JSONL v1 快照") }
        return ReplayDocument(groups: groups.sorted { $0.lastLine < $1.lastLine }, observations: count, bytes: totalBytes)
    }
}
