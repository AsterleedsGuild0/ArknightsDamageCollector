import Foundation

func runLiveTests() throws {
    var assertions = 0
    func expect(_ ok: Bool, _ message: String) throws { assertions += 1; try checked(ok, "Test failed: \(message)") }
    func sample(_ frame: Int, _ seconds: Double, _ damage: Double, _ token: String = "a", ended: Int = 0) -> Sample {
        Sample(status: "live", reason: nil, layout: "macos-copy-ios-2.8.01", battle_token: token, frame: frame, game_seconds: seconds, ended: ended,
               operators: damage < 0 ? [:] : ["char_example": Damage(physical: damage, arts: 0, true_damage: 0, elemental: 0)], observed_epoch: Double(frame))
    }
    for preparing in [false, true] {
        for end in [25.0, -1.0] {
            let reset = DamageHistory()
            reset.observe(sample(1, 1, 100))
            if preparing {
                var empty = sample(2, 1.5, -1); empty.battle_active = false
                reset.observe(empty)
            }
            var zero = sample(3, 2, 0); zero.battle_active = true
            reset.observe(zero)
            try expect(reset.display == nil, "An observed zero reset hides the previous group")
            let changed = reset.observe(sample(4, 3, end, ended: 1))
            try expect(reset.completed.first?.last.operators?["char_example"]?.total == 100 &&
                       reset.completed.first?.last.ended == 0, "No settlement can reuse a pre-reset group")
            try expect(end < 0 ? !changed && reset.display == nil : changed && reset.display?.number == 2,
                       "Only fresh counters may settle a new group after reset")
        }
    }
    for reconnect in [false, true] {
        let direct = DamageHistory()
        direct.observe(sample(10, 10, 600, ended: 1))
        if reconnect { direct.disconnect() }
        var newBattle = sample(1, 1, -1, "b"); newBattle.battle_active = true
        direct.observe(newBattle)
        try expect(direct.display == nil && direct.completed.count == 1, "A direct active reset hides but preserves history")
        newBattle.operators = sample(2, 2, 20).operators
        direct.observe(newBattle)
        try expect(direct.current?.number == 2, "Fresh counters appear in their own group after reconnect")
    }
    for (preferred, chinese) in [(["zh-Hant", "en"], false), (["ja", "zh-Hans"], true),
                                 (["zh_TW", "zh-HK", "zh-mo"], false), (["zh-Hant", "zh-CN"], true),
                                 (["EN", "zh-CN"], false), (["zh-Hans-TW"], true), (["ja"], false)] {
        try expect(prefersSimplifiedChinese(preferred) == chinese, "Use the first supported language and script")
    }
    for sameToken in [false, true] {
        let prepared = DamageHistory()
        prepared.observe(sample(300, 10, 600, ended: 1))
        let token = sameToken ? "a" : "b"
        var prep = sample(0, 0, -1, token); prep.battle_active = false
        prepared.observe(prep)
        prep.frame = 3; prep.game_seconds = 0.1
        prepared.observe(prep)
        try expect(prepared.display?.number == 1, "Retain the previous result during preparation")
        var fresh = sample(6, 0.2, -1, token); fresh.battle_active = true
        prepared.observe(fresh)
        try expect(prepared.display == nil && !prepared.waitingForBattle && prepared.completed.count == 1,
                   "A preparation reset clears the board on activation even before damage")
        prepared.observe(sample(30, 1, 10, token))
        try expect(prepared.current?.number == 2, "New counters belong to the next group")
    }
    for rewind in [true, false] {
        let recovered = DamageHistory()
        var accepted = sample(30, 1, 100)
        accepted.interrupted_after = true; accepted.reset_after = rewind
        recovered.observe(accepted)
        try expect(recovered.current?.last.frame == 30, "Preserve the accepted measurement")
        let settled = recovered.observe(sample(60, 2, -1, ended: 1))
        try expect(settled == !rewind && recovered.completed.count == 1 &&
                   recovered.completed[0].last.frame == (rewind ? 30 : 60) &&
                   recovered.completed[0].countersCarriedForward == !rewind,
                   "Only a confirmed rewind prevents a later empty end from carrying counters")
    }
    let placementGap = DamageHistory()
    var interrupted = sample(10, 10, 100)
    interrupted.interrupted_after = true
    placementGap.observe(interrupted)
    placementGap.observe(sample(11, 11, 300))
    try expect(placementGap.recentDPS() == nil && placementGap.display?.last.frame == 11, "An interruption never bridges two samples")
    placementGap.observe(sample(12, 12, 350))
    try expect(placementGap.recentDPS() == 50, "A new measured interval restores recent rates")
    try expect(operatorName("char_9999_example") == "example" && operatorName("char_example") == "char_example",
               "Missing operator names fall back to the codename or original malformed ID")
    try expect(LiveDiagnostic.consoleMessage(LiveDiagnostic.readUnavailable) == LiveDiagnostic.readUnavailable.message(chinese: false),
               "Command-line diagnostics always use English")
    let h = DamageHistory()
    h.observe(sample(10, 1, 100)); h.observe(sample(20, 2, 200))
    try expect(h.display?.last.operators?["char_example"]?.total == 200, "Snapshots must not be added")
    try expect(h.averageDPS(for: "char_example") == 100, "Game-time average DPS")
    try expect(h.recentDPS(for: "char_example") == 100, "Recent DPS")
    h.observe(sample(20, 2, 200)); try expect(h.completed.isEmpty, "Duplicate frame")
    try expect(!h.observe(sample(21, 2.1, -1)) && h.current?.number == 1 && h.completed.isEmpty &&
               h.display?.last.operators?["char_example"]?.total == 200 && h.recentDPS() == nil,
               "A missing table clears recent rates without completing the current round")
    h.observe(sample(22, 2.2, -1))
    try expect(h.observe(sample(30, 3, 300)) && h.current?.number == 1 && h.completed.isEmpty &&
               h.averageDPS(for: "char_example") == 100 && h.recentDPS() == nil,
               "Recovery after repeated empty frames preserves the round and starts a new rate baseline")
    h.observe(sample(31, 3.1, -1))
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
    try expect(!ending.observe(sample(11, 1.1, 100, ended: 1)) && ending.display?.last.game_seconds == 1,
               "An advancing spectator clock cannot dilute a completed local result")
    ending.observe(sample(11, 1.1, 110, ended: 1))
    try expect(ending.completed.count == 1 && ending.display?.last.operators?["char_example"]?.total == 110, "Settlement correction updates the same round")
    ending.observe(sample(12, 1.2, 110))
    try expect(ending.current == nil && ending.completed.count == 1, "A stale active frame cannot reopen settlement")
    let carried = DamageHistory()
    carried.observe(sample(10, 1, 100)); carried.observe(sample(11, 1.1, -1, ended: 1))
    try expect(carried.display?.last.ended == 1 && carried.display?.countersCarriedForward == true && carried.display?.last.operators?["char_example"]?.total == 100, "Empty settlement carries the last counters")
    try expect(carried.averageDPS(for: "char_example") == nil,
               "The fallback table cannot divide a carried counter by settlement time")
    try expect(carried.observe(sample(11, 1.1, 100, ended: 1)) && carried.display?.countersCarriedForward == false,
               "A measured settlement replaces equal carried counters")
    carried.observe(sample(12, 1.2, 120, ended: 1))
    try expect(carried.completed.count == 1 && carried.display?.countersCarriedForward == false && carried.display?.last.operators?["char_example"]?.total == 120, "Real settlement corrects carried counters")
    carried.observe(sample(13, 1.3, -1, ended: 1))
    try expect(carried.display?.last.frame == 12, "An empty teardown cannot replace confirmed settlement")
    carried.observe(sample(1, 0.1, -1)); carried.observe(sample(2, 0.2, 10))
    try expect(carried.current?.number == 2 && carried.current?.last.operators?["char_example"]?.total == 10, "No counters cross a round reset")
    let clearing = DamageHistory()
    clearing.observe(sample(10, 1, 100))
    clearing.observe(sample(11, 1.1, -1))
    clearing.observe(sample(12, 1.2, -1, ended: 1))
    try expect(clearing.completed.count == 1 && clearing.display?.countersCarriedForward == true &&
               clearing.display?.last.operators?["char_example"]?.total == 100, "An intermediate empty table still settles the same round")
    clearing.observe(sample(13, 1.3, 95, ended: 1))
    try expect(clearing.completed.count == 1 && clearing.display?.countersCarriedForward == false &&
               clearing.display?.last.operators?["char_example"]?.total == 95, "Lower authoritative totals correct the carried round")
    clearing.observe(sample(14, 1.4, 10))
    try expect(clearing.current == nil && clearing.completed.count == 1, "A lower stale active row cannot reopen settlement")
    let missingStats = DamageHistory()
    missingStats.observe(sample(10, 1, 100))
    missingStats.observe(Sample(status: "waiting", reason: "no_character_stats", observed_epoch: 11))
    try expect(missingStats.observe(sample(12, 1.2, -1, ended: 1)) && missingStats.completed.count == 1 &&
               missingStats.display?.countersCarriedForward == true &&
               missingStats.display?.last.operators?["char_example"]?.total == 100,
               "Missing stats keep the same battle eligible for an empty settlement")
    let resetAfterGap = DamageHistory()
    resetAfterGap.observe(sample(10, 1, 100))
    resetAfterGap.observe(sample(11, 1.1, -1))
    resetAfterGap.observe(sample(12, 1.2, 20))
    try expect(resetAfterGap.current?.number == 2 && resetAfterGap.completed.count == 1,
               "A real counter reset after a gap still starts a new group")
    resetAfterGap.observe(sample(13, 1.3, -1))
    try expect(!resetAfterGap.observe(sample(14, 1.4, -1, "b", ended: 1)) &&
               resetAfterGap.completed.last?.last.ended == 0,
               "An empty settlement cannot inherit counters from a different battle")
    let transition = DamageHistory()
    var active = sample(100, 20, 150); active.battle_active = true
    transition.observe(active)
    var prep = sample(101, 20.1, -1); prep.battle_active = false
    transition.observe(prep)
    active.frame = 102; active.game_seconds = 20.2
    try expect(!transition.observe(active) && transition.completed.count == 1 && transition.current == nil,
               "The old positive table cannot become a new round after empty preparation")
    active.frame = 1; active.game_seconds = 0.5
    try expect(transition.observe(active) && transition.current?.number == 2, "Clock reset releases the pending transition")
    let stale = DamageHistory()
    active.frame = 100; active.game_seconds = 20
    stale.observe(active); stale.observe(prep)
    var empty = sample(102, 20.2, -1); empty.battle_active = true
    stale.observe(empty)
    active.frame = 103; active.game_seconds = 20.3
    try expect(!stale.observe(active) && stale.current == nil && stale.completed.count == 1,
               "Empty active ticks must not release the preparation guard")
    active.frame = 102; active.game_seconds = 20.1
    try expect(stale.observe(active) && stale.current?.number == 2, "A clock rewind after an empty active tick starts a group")
    for marker in ["a", "b"] {
        let rewind = DamageHistory()
        rewind.observe(sample(100, 20, 150))
        var next = sample(1, 0.1, -1, marker); next.battle_active = false
        rewind.observe(next)
        try expect(!rewind.observe(sample(110, 21, -1, ended: 1)) && rewind.completed.last?.last.ended == 0,
                   "A preparation reset rules out carry-forward even after the clock catches up")
    }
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
    do { _ = try InstanceLock(path: temporary.appendingPathComponent("instance.lock")) } catch LiveDiagnostic.appBusy { duplicateLockRejected = true }
    try expect(duplicateLockRejected, "Concurrent preparation or GUI instances are rejected")
    withExtendedLifetime(firstLock) {}
    try expect(operatorName("char_4166_varkis") == "摆渡人" && operatorName("char_367_swllow") == "灰喉", "Bundled operator names")
    try expect(operatorName("char_unknown") == "char_unknown", "Unknown operators retain their ID")
    let pause = DamageHistory()
    pause.observe(sample(10, 1, 100)); pause.observe(sample(20, 2, 200)); pause.suspendRecent()
    try expect(pause.recentDPS(for: "char_example") == nil, "Pause invalidates the recent window")
    try expect(pause.current?.last.operators?["char_example"]?.total == 200, "Pause preserves cumulative damage")
    pause.observe(sample(100, 10, 1000))
    try expect(pause.current?.number == 1 && pause.recentDPS(for: "char_example") == nil, "Resume does not fabricate DPS over an unobserved interval")
    pause.observe(sample(110, 11, 1100))
    try expect(pause.recentDPS(for: "char_example") == 100, "Recent DPS resumes after two observations")
    let partial = DamageHistory()
    for second in 1...4 {
        var row = sample(second, Double(second), Double(second * 100))
        row.operators?["char_example"]?.healing = second == 2 ? nil : Double(second * 20)
        partial.observe(row)
        if second == 3 {
            try expect(partial.recentHPS() == nil && partial.recentHPS(for: "char_example") == nil &&
                       partial.recentDPS() == 100,
                       "HPS cannot cross a missing healing counter, even when damage is continuous")
        }
    }
    try expect(partial.recentHPS() == 20 && partial.recentHPS(for: "char_example") == 20,
               "One measured second after a missing healing value restores HPS")
    let multiple = DamageHistory()
    var mixed = sample(1, 1, 100)
    mixed.operators?["char_second"] = Damage(physical: 0, arts: 80, true_damage: 30, elemental: 20)
    multiple.observe(mixed)
    try expect(multiple.display?.last.operators?.count == 2, "Separate operators retain separate counters")
    try expect(multiple.averageDPS(for: "char_second") == 130, "All four damage categories contribute to DPS")
    multiple.observe(mixed)
    try expect(multiple.display?.last.operators?.values.reduce(0, { $0 + $1.total }) == 230, "Duplicate snapshots cannot increase multi-operator totals")
    print("Live statistics: \(assertions) assertions passed; synthetic fixtures only")
}
