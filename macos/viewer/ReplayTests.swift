import Foundation
import Darwin

func runReplayTests() throws {
    var assertions = 0
    func expect(_ condition: Bool, _ message: String) throws {
        assertions += 1
        if !condition { throw ReplayError.invalid("Test failed: \(message)") }
    }
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent("dps-viewer-tests-\(UUID().uuidString)")
    try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
    defer { try? FileManager.default.removeItem(at: directory) }
    let file = directory.appendingPathComponent("capture.jsonl")
    func entry(capture: String = "capture", stream: UInt64 = 1, round: UInt64 = 1, frame: UInt64 = 30,
               seconds: Double = 1, damage: Double = 100, ended: Bool = false, carried: Bool = false,
               layout: String = "windows-pc-2.8.01") -> ReplayEntry {
        ReplayEntry(schema_version: 1, source_layout: layout, capture_id: capture, stream_id: stream,
                    counters_carried_forward: carried, round_marker: round, frame: frame, game_seconds: seconds,
                    ended: ended, operators: ["char_example": Damage(physical: damage, arts: 20, true_damage: 0, elemental: 0)])
    }
    let encoder = JSONEncoder()
    func data(_ entries: [ReplayEntry]) throws -> Data {
        var output = Data()
        for value in entries { output.append(try encoder.encode(value)); output.append(10) }
        return output
    }
    func load(_ bytes: Data) throws -> ReplayDocument {
        try bytes.write(to: file); return try ReplayDocument.load(file)
    }
    func rejects(_ bytes: Data, _ message: String) throws {
        var rejected = false
        do { _ = try load(bytes) } catch { rejected = true }
        try expect(rejected, message)
    }

    let first = entry(), last = entry(frame: 60, seconds: 2, damage: 220)
    let simple = try load(data([first, last, last]))
    try expect(simple.observations == 3 && simple.groups.count == 1, "Repeated snapshots remain one group")
    try expect(simple.groups[0].last.total == 240 && simple.groups[0].last.averageDPS == 120, "Never sum cumulative snapshots")
    let separate = try load(data([first, entry(stream: 2), entry(round: 2), entry(capture: "another")]))
    try expect(separate.groups.count == 4, "Group by capture, stream and round")
    let interleaved = try load(data([first, entry(capture: "another"), last]))
    try expect(interleaved.groups.last?.last.capture_id == "capture" && interleaved.groups.last?.observations == 2, "Sort groups by their last observation")
    let settlement = try load(data([first, entry(frame: 60, seconds: 2, ended: true, carried: true),
                                   entry(frame: 60, seconds: 2, damage: 150, ended: true)]))
    try expect(settlement.groups.count == 1 && settlement.groups[0].last.total == 170 && !settlement.groups[0].last.counters_carried_forward, "Real settlement corrects carried counters")
    let held = try load(data([first, entry(frame: 60, seconds: 2, ended: true, carried: true)])).groups[0].last
    try expect(held.total == 120 && held.averageDPS == nil && held.average(held.operators["char_example"]?.total) == nil,
               "Carried totals never create team or operator averages")
    try expect(settlement.groups[0].last.averageDPS == 85, "A measured correction restores averages")
    do {
        _ = try load(Data("invalid".utf8))
        try expect(false, "Invalid data must be rejected")
    } catch let error as ReplayError {
        try expect(error.message(chinese: true).contains("第 1 行") && error.message(chinese: false).contains("Line 1"),
                   "Line diagnostics are localized independently of the CLI")
    }
    let noNewline = try load(encoder.encode(first))
    try expect(noNewline.observations == 1, "A complete last line needs no newline")
    var crlf = Data("\r\n \t\r\n".utf8); crlf.append(try encoder.encode(first)); crlf.append(contentsOf: [13, 10])
    try expect(try load(crlf).observations == 1, "CRLF and blank lines")
    var padded = try encoder.encode(first)
    padded.append(Data(repeating: 32, count: ReplayDocument.maximumLineBytes - padded.count)); padded.append(10)
    try expect(try load(padded).observations == 1, "A line crossing chunk boundaries is complete")
    let zero = try load(data([entry(seconds: 0)]))
    try expect(zero.groups[0].last.averageDPS == nil, "Zero time has no defined DPS")
    var empty = try JSONSerialization.jsonObject(with: encoder.encode(first)) as! [String: Any]
    empty["operators"] = [:] as [String: Any]
    let emptyDocument = try load(JSONSerialization.data(withJSONObject: empty))
    try expect(emptyDocument.groups[0].last.total == nil, "Missing counters are not zero damage")
    try rejects(Data(), "Reject empty file")
    var partial = try data([first]); partial.append(Data("{\"schema_version\":".utf8))
    try rejects(partial, "Reject a partial tail without accepting a partial document")
    try rejects(Data(repeating: 32, count: ReplayDocument.maximumLineBytes + 1), "Reject an oversized line")
    try rejects(try data([entry(damage: -1)]), "Reject negative counters")
    try rejects(try data([entry(ended: false, carried: true)]), "Carried counters require settlement")
    try rejects(try data([last, first]), "Reject a backwards clock within one group")
    try rejects(try data([first, entry(layout: "different")] ), "Reject layout changes inside one group")
    var fields = try JSONSerialization.jsonObject(with: encoder.encode(first)) as! [String: Any]
    fields["schema_version"] = 2
    try rejects(JSONSerialization.data(withJSONObject: fields), "Reject unknown schema versions")
    fields["schema_version"] = 1; fields["stream_id"] = -1
    try rejects(JSONSerialization.data(withJSONObject: fields), "Reject negative stream IDs")
    fields["stream_id"] = 1; fields.removeValue(forKey: "counters_carried_forward")
    try rejects(JSONSerialization.data(withJSONObject: fields), "Required fields are not defaulted")
    let wideID = try load(data([entry(stream: UInt64.max)]))
    try expect(wideID.groups[0].last.stream_id == UInt64.max, "Preserve full-width Windows IDs")
    try rejects(try data((0...ReplayDocument.maximumGroups).map { entry(round: UInt64($0)) }), "Bound the number of groups")
    try Data().write(to: file)
    let largeFile = try FileHandle(forWritingTo: file)
    try largeFile.truncate(atOffset: UInt64(ReplayDocument.maximumBytes + 1)); try largeFile.close()
    var tooLarge = false
    do { _ = try ReplayDocument.load(file) } catch { tooLarge = true }
    try expect(tooLarge, "Reject oversized files before reading")
    try data([first]).write(to: file)
    var cancelled = false
    do { _ = try ReplayDocument.load(file, cancelled: { true }) } catch ReplayError.cancelled { cancelled = true }
    try expect(cancelled, "Cancel superseded imports")
    let fifo = directory.appendingPathComponent("pipe")
    try expect(mkfifo(fifo.path, 0o600) == 0, "Create a FIFO test fixture")
    var notRegular = false
    do { _ = try ReplayDocument.load(fifo) } catch { notRegular = true }
    try expect(notRegular, "A FIFO cannot block the importer")
    try expect(operatorName("char_4166_varkis") == "摆渡人", "Bundled operator names")
    try expect(operatorName("char_unknown") == "char_unknown", "Unknown operator IDs remain visible")
    print("Passed \(assertions) viewer assertions")
}
