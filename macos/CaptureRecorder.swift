import Foundation
import Darwin

// JSONL v1 for legacy damage-only samples; v2 adds observed healing counters.
struct CaptureEntry: Codable {
    var schema_version = 1
    var source_layout = "macos-copy-ios-2.8.01"
    var capture_id: String
    var stream_id = 1
    var counters_carried_forward: Bool
    var round_marker: Int
    var frame: Int
    var game_seconds: Double
    var ended: Bool
    var operators: [String: Damage]
}

final class CaptureRecorder {
    let id = "\(Int(Date().timeIntervalSince1970))-\(UUID().uuidString)"
    let directory: URL
    private var output: FileHandle?
    var url: URL { directory.appendingPathComponent("\(id).jsonl") }
    init(directory: URL) { self.directory = directory }
    deinit { try? output?.close() }

    func append(_ round: DamageRound) throws {
        let sample = round.last
        try checked(sample.isValid, "Cannot record an invalid frame")
        if output == nil {
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
            let fd = open(url.path, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, 0o600)
            try checked(fd >= 0, "Cannot create capture file (\(errno))")
            output = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
        }
        let entry = CaptureEntry(schema_version: sample.operators!.values.contains { $0.healing != nil } ? 2 : 1,
                                 capture_id: id, counters_carried_forward: round.countersCarriedForward,
                                 round_marker: round.number, frame: sample.frame!, game_seconds: sample.game_seconds!,
                                 ended: sample.ended == 1, operators: sample.operators!)
        var data = try JSONEncoder().encode(entry); data.append(10)
        // FileHandle writes immediately, so a live file reader sees each line.
        try output!.write(contentsOf: data)
    }
}
