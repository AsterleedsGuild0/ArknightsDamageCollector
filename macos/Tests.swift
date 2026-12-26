import Foundation

func runTests() throws {
    var assertions = 0
    func expect(_ ok: Bool, _ message: String) throws { assertions += 1; try checked(ok, "Test failed: \(message)") }
    func sample(_ frame: Int, _ seconds: Double, _ damage: Double, _ token: String = "a", ended: Int = 0) -> Sample {
        Sample(status: "live", reason: nil, layout: "macos-copy-ios-2.8.01", battle_token: token, frame: frame, game_seconds: seconds, ended: ended,
               operators: damage < 0 ? [:] : ["char_example": Damage(physical: damage, arts: 0, true_damage: 0, elemental: 0)], observed_epoch: Double(frame))
    }
    let h = DamageHistory()
    h.observe(sample(10, 1, 100)); h.observe(sample(20, 2, 200))
    try expect(h.display?.last.operators?["char_example"]?.total == 200, "Snapshots must not be added")
    try expect(h.averageDPS(for: "char_example") == 100, "Game-time average DPS")
    try expect(h.recentDPS(for: "char_example") == 100, "Recent DPS")
    h.observe(sample(20, 2, 200)); try expect(h.completed.isEmpty, "Duplicate frame")
    h.observe(sample(21, 2.1, -1)); try expect(h.current == nil && h.display?.last.operators?["char_example"]?.total == 200, "Cleared table preserves observed total")
    h.observe(sample(1, 0.5, 50)); try expect(h.current?.number == 2, "Clock reset starts a new round")
    h.observe(sample(2, 1, 30)); try expect(h.current?.number == 3, "Counter reset cannot be a negative hit")
    h.observe(sample(3, 1.5, 90, "b")); try expect(h.current?.number == 4, "Identity change")
    var invalid = sample(4, 2, 999); invalid.operators?["char_example"]?.arts = .nan
    try expect(!h.observe(invalid) && h.current?.last.frame == 3, "Reject nonfinite damage")
    invalid = sample(4, 2, 999); invalid.status = "rejected_snapshot"
    try expect(!h.observe(invalid) && h.current?.last.frame == 3, "Reject incoherent snapshot")
    h.disconnect(); try expect(h.current == nil && h.display?.last.frame == 3, "Detach preserves record")
    let ending = DamageHistory()
    ending.observe(sample(10, 1, 100, ended: 1)); ending.observe(sample(10, 1, 100, ended: 1))
    try expect(ending.completed.count == 1, "Repeated settlement is one round")
    ending.observe(sample(11, 1.1, 110, ended: 1))
    try expect(ending.completed.count == 1 && ending.display?.last.operators?["char_example"]?.total == 110, "Settlement correction updates the same round")
    ending.observe(sample(12, 1.2, 110))
    try expect(ending.current == nil && ending.completed.count == 1, "A stale active frame cannot reopen settlement")
    let carried = DamageHistory()
    carried.observe(sample(10, 1, 100)); carried.observe(sample(11, 1.1, -1, ended: 1))
    try expect(carried.display?.last.ended == 1 && carried.display?.countersCarriedForward == true && carried.display?.last.operators?["char_example"]?.total == 100, "Empty settlement carries the last counters")
    carried.observe(sample(12, 1.2, 120, ended: 1))
    try expect(carried.completed.count == 1 && carried.display?.countersCarriedForward == false && carried.display?.last.operators?["char_example"]?.total == 120, "Real settlement corrects carried counters")
    carried.observe(sample(13, 1.3, -1, ended: 1))
    try expect(carried.display?.last.frame == 12, "An empty teardown cannot replace confirmed settlement")
    carried.observe(sample(1, 0.1, -1)); carried.observe(sample(2, 0.2, 10))
    try expect(carried.current?.number == 2 && carried.current?.last.operators?["char_example"]?.total == 10, "No counters cross a round reset")
    let gap = DamageHistory()
    gap.observe(sample(1, 1, 100)); gap.observe(sample(100, 20, 1000))
    try expect(gap.recentDPS(for: "char_example") == nil, "Long sampling gaps do not pretend to be five-second DPS")
    var sameFrameEnd = sample(100, 20, 1000); sameFrameEnd.ended = 1
    gap.observe(sameFrameEnd)
    try expect(gap.current == nil && gap.completed.count == 1, "An ended flag change at the same frame is accepted")
    let temporary = FileManager.default.temporaryDirectory.appendingPathComponent("arknights-dps-tests-\(UUID().uuidString)")
    defer { try? FileManager.default.removeItem(at: temporary) }
    let recorder = CaptureRecorder(directory: temporary)
    try expect(!FileManager.default.fileExists(atPath: temporary.path), "No capture is created before valid damage")
    try recorder.append(ending.display!)
    let rows = try String(contentsOf: recorder.url, encoding: .utf8).split(separator: "\n")
    let entry = try JSONDecoder().decode(CaptureEntry.self, from: Data(rows[0].utf8))
    try expect(rows.count == 1 && entry.schema_version == 1 && entry.ended && entry.operators["char_example"]?.total == 110, "JSONL v1 is readable before close")
    let attributes = try FileManager.default.attributesOfItem(atPath: recorder.url.path)
    try expect(attributes[.posixPermissions] as? Int == 0o600, "Capture is private to the current user")
    let firstLock = try InstanceLock(path: temporary.appendingPathComponent("instance.lock"))
    var duplicateLockRejected = false
    do { _ = try InstanceLock(path: temporary.appendingPathComponent("instance.lock")) } catch { duplicateLockRejected = true }
    try expect(duplicateLockRejected, "Concurrent preparation or GUI instances are rejected")
    withExtendedLifetime(firstLock) {}
    try expect(operatorName("char_4166_varkis") == "摆渡人" && operatorName("char_367_swllow") == "灰喉", "Bundled operator names")
    try expect(operatorName("char_unknown") == "char_unknown", "Unknown operators retain their ID")
    let originals = temporary.appendingPathComponent("originals"), privateDocuments = temporary.appendingPathComponent("isolated/Documents")
    try FileManager.default.createDirectory(at: originals, withIntermediateDirectories: true)
    try Data("original-bundle".utf8).write(to: originals.appendingPathComponent("asset.ab"))
    try Data("original-manifest".utf8).write(to: originals.appendingPathComponent("manifest.ab"))
    try Data(#"{"abInfos":[{"name":"asset.ab"},{"name":"manifest.ab"}]}"#.utf8).write(to: originals.appendingPathComponent("persistent_res_list.json"))
    let resourcePreparation = Preparation(source: temporary, payload: temporary, resources: originals, documents: privateDocuments)
    try resourcePreparation.prepareResources(progress: { _ in }, manifest: "manifest.ab")
    let view = privateDocuments.appendingPathComponent("Bundles")
    try expect(try view.appendingPathComponent("asset.ab").resourceValues(forKeys: [.isSymbolicLinkKey]).isSymbolicLink == true, "Asset bundles are shared by link")
    try expect(try view.appendingPathComponent("manifest.ab").resourceValues(forKeys: [.isSymbolicLinkKey]).isSymbolicLink == false, "Control manifest is private")
    try Data("private-update".utf8).write(to: view.appendingPathComponent("manifest.ab"))
    try expect(try String(contentsOf: originals.appendingPathComponent("manifest.ab"), encoding: .utf8) == "original-manifest", "Private manifest writes cannot change the original")
    try resourcePreparation.prepareResources(progress: { _ in }, manifest: "manifest.ab")
    try expect(try String(contentsOf: view.appendingPathComponent("manifest.ab"), encoding: .utf8) == "private-update", "Repeated resource preparation preserves private updates")
    for value in ["../escape", "/absolute", "a//b", "a/./b", ""] { try expect(!safeRelative(value), "Reject unsafe resource path") }
    try expect(safeRelative("sub/resource.ab"), "Valid relative resource path")
    var macho = Data(repeating: 0, count: 512)
    macho.set32(0, 0xfeedfacf); macho.set32(4, 0x0100000c); macho.set32(16, 2); macho.set32(20, 168)
    macho.set32(32, 0x19); macho.set32(36, 152); macho.set32(96, 1)
    macho.set32(32+72+40, 32); macho.set32(32+72+48, 256)
    macho.set32(184, 0x25); macho.set32(188, 16)
    for i in 256..<288 { macho[i] = UInt8(i-256) }
    let patched = try catalystImage(macho)
    try expect(try patched.u32(184) == 0x32 && patched.u32(192) == 6, "Legacy iOS platform converted")
    try expect(patched[256...] == macho[256...], "Instruction bytes preserved")
    var encrypted = macho; encrypted.set32(184, 0x2c); encrypted.set32(188, 24); encrypted.set32(200, 1); encrypted.set32(20, 176)
    var rejected = false
    do { _ = try catalystImage(encrypted) } catch { rejected = true }
    try expect(rejected, "Encrypted framework rejected")
    print("Passed \(assertions) assertions")
}
