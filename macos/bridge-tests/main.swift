import Foundation

do {
    var count = 0
    func expect(_ value: Bool, _ reason: String) throws { count += 1; try checked(value, reason) }
    let directory = URL(fileURLWithPath: CommandLine.arguments[1], isDirectory: true)
    let names = LiveNames(tableURL: nil, language: "zh-CN")
    let runtime = ExistingRuntime(gameURL: directory.appendingPathComponent("fixture.app"),
                                  collectorURL: directory.appendingPathComponent("reader"))
    try expect(runtime.matches(runtime.gameURL) && !runtime.matches(directory.appendingPathComponent("other/fixture.app")),
               "The overlay and collection must both require the verified game path")
    var now = 1.0
    var states: [LivePresentation] = []
    let session = LiveSession(resources: directory, captureDirectory: directory.appendingPathComponent("unused"),
                              names: names, clock: { now }, publish: { states.append($0) })
    func sample(_ frame: Int, _ seconds: Double, _ total: Double, token: String = "test") -> Sample {
        Sample(status: "live", reason: nil, layout: "test-fixture", battle_token: token,
               frame: frame, game_seconds: seconds, ended: 0,
               operators: ["char_4166_varkis": Damage(physical: total, arts: 0, true_damage: 0, elemental: 0)],
               observed_epoch: 1000 + seconds)
    }
    session.connected = true
    let beforeLiveCount = states.count
    try session.accept(sample(30, 1, 100)); now = 2
    try expect(states.count == beforeLiveCount + 1, "Phase transition during accept emits once without duplicating snapshots")
    try session.accept(sample(60, 2, 250))
    try expect(states.last?.total == 250 && states.last?.averageDps == 125 && states.last?.recentDps == 150,
               "Cumulative snapshots, game-time average, and team recent DPS reach the presentation")
    try expect(states.last?.rows.first?.recentDps == 150 && states.last?.phase == "live", "Recent DPS is streamed while live")
    try expect(states.last?.rows.first?.name == "varkis", "No usable GUI table means codenames, even with legacy resources")
    let json = try JSONEncoder().encode(states.last!)
    let decoded = try JSONDecoder().decode(LivePresentation.self, from: json)
    try expect(decoded.rateSegment == 0, "The GUI receives the initial continuity segment")
    try expect(decoded.total == 250 && decoded.recentDps == 150 && decoded.observedAt == 1002000, "The presentation survives the wire format")
    do {
        var arrival = 0.0
        var display = LivePresentation()
        let recovery = LiveSession(resources: directory, captureDirectory: directory, names: names,
                                   clock: { arrival }, publish: { display = $0 })
        recovery.connected = true
        try recovery.accept(sample(30, 1, 100))
        arrival = 3
        try recovery.accept(sample(60, 2, 200))
        try expect(display.recentDps == 100, "Three seconds alone do not break a rate window")
        let segment = display.rateSegment
        arrival = 6.2
        try recovery.accept(sample(90, 3, 500))
        try expect(display.total == 500 && display.recentDps == nil && display.rows.first?.recentDps == nil &&
                   display.rateSegment != segment, "Late recovery breaks continuity even without a health poll")
        arrival = 7.2
        try recovery.accept(sample(120, 4, 550))
        try expect(display.recentDps == 50, "Recovery starts a fresh baseline without losing counters")
    }
    let beforeDuplicate = states.count
    try session.accept(sample(60, 2, 250))
    try expect(states.count == beforeDuplicate, "Identical ticks do not trigger duplicate dashboard and overlay rendering")
    var placementOnly = sample(60, 2, 250)
    placementOnly.board = OverlayPlacement(level: "test", width: 2, height: 2,
        units: [OverlayUnit(key: "char_4166_varkis", col: 0, row: 1, height: 0)])
    try session.accept(placementOnly)
    try expect(states.last?.board == nil && states.last?.total == 250,
               "A same-side position matching the local operator key alone is never published")
    placementOnly.board = OverlayPlacement(level: "test", width: 2, height: 2,
        units: [OverlayUnit(key: "char_4166_varkis", col: 0, row: 1, height: 0, verifiedLocal: true)])
    try session.accept(placementOnly)
    try expect(states.count == beforeDuplicate + 1 && states.last?.board == placementOnly.board,
               "A placement-only change still refreshes the overlay")
    var oversizedBoard = placementOnly
    oversizedBoard.board = OverlayPlacement(level: String(repeating: "中", count: 86), width: 2, height: 2, units: [])
    try session.accept(oversizedBoard)
    try expect(states.last?.board == nil && states.last?.total == 250,
               "An oversized UTF-8 level is omitted without dropping damage totals")
    let oversizedKey = OverlayPlacement(level: "test", width: 2, height: 2,
        units: [OverlayUnit(key: "char_" + String(repeating: "中", count: 36), col: 0, row: 1, height: 0, verifiedLocal: true)])
    try expect(!oversizedKey.valid, "Placement keys use the dashboard's byte limit")
    var rowLimit = placementOnly
    let id = "char_" + String(repeating: "中", count: 83) + "ab"
    let damage = Damage(physical: 1, arts: 0, true_damage: 0, elemental: 0)
    rowLimit.operators = [id: damage]
    try expect(rowLimit.isValid, "A 256-byte operator ID is valid")
    rowLimit.operators = [id + "c": damage]
    try expect(!rowLimit.isValid, "An overlong operator ID cannot replace the last valid dashboard sample")
    session.pause()
    try expect(states.last?.phase == "paused" && states.last?.total == 250 && states.last?.recentDps == nil && states.last?.rows.first?.recentDps == nil, "Pause preserves totals without a stale recent DPS")
    session.monitoring = true; session.connected = true; now = 10
    try session.accept(sample(300, 10, 1000))
    try expect(states.last?.rateSegment != decoded.rateSegment, "A pause breaks chart continuity without splitting the round")
    try expect(states.last?.round == 1 && states.last?.rows.first?.recentDps == nil, "Resume keeps the round and does not count the unobserved gap")
    now = 14; session.refreshHealth()
    try expect(states.last?.phase == "delayed" && states.last?.total == 1000, "A stalled pipe is visibly delayed")
    now = 15; try session.accept(sample(3, 0.1, 15, token: "next"))
    try expect(states.last?.round == 2 && states.last?.total == 15, "A new round never adds previous totals")
    var invalid = sample(6, 0.2, 99, token: "next")
    invalid.operators?["char_4166_varkis"]?.physical = -1
    var rejected = false
    do { try session.accept(invalid) } catch { rejected = true }
    try expect(rejected && session.history.display?.last.operators?["char_4166_varkis"]?.total == 15, "Invalid damage never replaces observed counters")
    try session.accept(Sample(status: "waiting", reason: nil, layout: nil, battle_token: nil,
                              frame: nil, game_seconds: nil, ended: nil, operators: nil, observed_epoch: 2000))
    try expect(states.last?.observedAt == 1000100 && states.last?.total == 15,
               "Waiting retains the damage observation timestamp, not the latest status timestamp")
    try expect(states.last?.totalHealing == nil && states.last?.rows.first?.healing == nil,
               "Legacy damage-only samples do not fabricate zero healing")

    func healingSample(_ frame: Int, _ seconds: Double, _ healing: Double, ended: Int = 0) -> Sample {
        Sample(status: "live", reason: nil, layout: "test-fixture", battle_token: "healing",
               frame: frame, game_seconds: seconds, ended: ended,
               operators: ["char_test_medic": Damage(physical: 0, arts: 0, true_damage: 0, elemental: 0, healing: healing)],
               observed_epoch: 2000 + seconds)
    }
    var staged = LivePresentation()
    let staging = LiveSession(resources: directory, captureDirectory: directory.appendingPathComponent("unused"),
                              names: names, clock: { now }, publish: { staged = $0 })
    staging.connected = true
    var prior = sample(90, 3, 100); prior.ended = 1
    try staging.accept(prior)
    var stale = healingSample(120, 4, 2000); stale.battle_active = false
    try staging.accept(stale)
    try expect(staged.round == 1 && staged.total == 100, "Changing token during preparation retains the prior result")
    stale.frame = 123; stale.game_seconds = 4.1; stale.battle_active = true
    let staleResult = try staging.accept(stale)
    try expect(staleResult == nil && staged.rows.isEmpty && staged.round == nil,
               "Activation clears the prior result without promoting unchanged preparation healing")
    var fresh = healingSample(30, 1, 20); fresh.battle_active = true
    try staging.accept(fresh)
    try expect(staged.round == 2 && staged.totalHealing == 20, "The reset starts just one new measured group")

    now = 16; try session.accept(healingSample(30, 1, 100))
    try expect(states.last?.phase == "live" && states.last?.total == 0 && states.last?.totalHealing == 100,
               "A healing-only operator starts live statistics without damage")
    now = 17; try session.accept(healingSample(60, 2, 300))
    try expect(states.last?.totalHealing == 300 && states.last?.averageHps == 150 && states.last?.recentHps == 200,
               "HPS uses cumulative healing and game time without adding snapshots")
    try expect(states.last?.rows.first?.healing == 300 && states.last?.rows.first?.averageHps == 150 && states.last?.rows.first?.recentHps == 200,
               "Per-operator healing reaches the presentation independently of DPS")
    let healingJSON = try JSONEncoder().encode(states.last!)
    let healingDecoded = try JSONDecoder().decode(LivePresentation.self, from: healingJSON)
    try expect(healingDecoded.totalHealing == 300 && healingDecoded.rows.first?.healing == 300,
               "Healing survives the presentation wire format")
    let captureDirectory = FileManager.default.temporaryDirectory.appendingPathComponent("adc-hps-tests-\(UUID().uuidString)")
    defer { try? FileManager.default.removeItem(at: captureDirectory) }
    let recorder = CaptureRecorder(directory: captureDirectory)
    try recorder.append(session.history.display!)
    let recorded = try JSONDecoder().decode(CaptureEntry.self, from: Data(contentsOf: recorder.url))
    try expect(recorded.schema_version == 2 && recorded.operators["char_test_medic"]?.healing == 300,
               "Healing is recorded as JSONL v2")
    // Exercise the same accept -> append path as the live reader, including
    // what the GUI receives and the group markers actually written to JSONL.
    var gapState = LivePresentation()
    let gapSession = LiveSession(resources: directory, captureDirectory: captureDirectory, names: names,
                                 clock: { now }, publish: { gapState = $0 })
    gapSession.connected = true
    let gapRecorder = CaptureRecorder(directory: captureDirectory)
    func sendCounters(_ second: Int, _ amount: Double?, ended: Int = 0) throws {
        var value = healingSample(30 * second, Double(second), (amount ?? 0) * 2, ended: ended)
        value.battle_active = true
        if let amount = amount { value.operators?["char_test_medic"]?.physical = amount }
        else { value.operators = [:] }
        if let round = try gapSession.accept(value) { try gapRecorder.append(round) }
    }
    try sendCounters(1, 100); try sendCounters(2, 200)
    let observed = gapState.observedAt
    try expect(gapState.recentDps == 100 && gapState.recentHps == 200, "Both rates have a live baseline")
    let missingTable = Sample(status: "waiting", reason: "no_character_stats", observed_epoch: 3)
    try gapSession.accept(missingTable)
    try expect(gapState.phase == "waitingDamage" && gapState.groupState == "active" && gapState.round == 1 &&
               gapState.total == 200 && gapState.totalHealing == 400 && gapState.recentDps == nil &&
               gapState.recentHps == nil && gapState.board == nil && gapSession.history.completed.isEmpty,
               "Missing stats suspend rates and placement without ending the current group")
    try sendCounters(3, nil)
    try expect(gapState.round == 1 && gapState.groupState == "active" && gapState.phase == "live" &&
               gapState.observedAt == observed && gapState.gameSeconds == 2 &&
               gapState.total == 200 && gapState.totalHealing == 400 &&
               gapState.recentDps == nil && gapState.recentHps == nil,
               "An empty frame keeps the last observation active and invalidates both rates")
    try sendCounters(4, 350)
    try expect(gapState.round == 1 && gapState.total == 350 && gapState.totalHealing == 700 &&
               gapState.recentDps == nil && gapState.recentHps == nil,
               "Recovered counters stay in the original group without averaging across the gap")
    try sendCounters(5, 400)
    try expect(gapState.recentDps == 50 && gapState.recentHps == 100,
               "The first full second after recovery restores DPS and HPS")
    try sendCounters(6, nil); try sendCounters(7, nil, ended: 1)
    let entries = try Data(contentsOf: gapRecorder.url).split(separator: 10).map {
        try JSONDecoder().decode(CaptureEntry.self, from: $0)
    }
    try expect(entries.map(\.frame) == [30, 60, 120, 150, 210] && entries.allSatisfy { $0.round_marker == 1 },
               "Temporary gaps write no rows and recovery does not split JSONL groups")
    try expect(gapState.averageDps == nil && gapState.averageHps == nil &&
               gapState.rows.first?.averageDps == nil && gapState.rows.first?.averageHps == nil,
               "Carried totals cannot establish an average at the settlement time")
    try expect(entries.last?.ended == true && entries.last?.counters_carried_forward == true &&
               entries.last?.operators["char_test_medic"]?.total == 400 &&
               entries.last?.operators["char_test_medic"]?.healing == 800 &&
               gapState.groupState == "carriedForward" && gapSession.history.completed.count == 1,
               "An empty settlement after a gap carries the last real damage and healing exactly once")

    var ready = healingSample(0, 0, 0)
    ready.battle_token = "next"; ready.operators = [:]; ready.battle_active = false
    try gapSession.accept(ready)
    ready.frame = 3; ready.game_seconds = 0.1; ready.battle_active = true
    try gapSession.accept(ready)
    try expect(gapState.phase == "waitingDamage" && gapState.round == nil && gapState.rows.isEmpty &&
               gapSession.history.completed.count == 1, "Activation after a preparation reset clears the live board")
    var accepted = healingSample(30, 1, 50)
    accepted.battle_token = "next"; accepted.battle_active = true
    accepted.interrupted_after = true; accepted.reset_after = true
    try gapSession.accept(accepted)
    var recovered = healingSample(60, 2, 0, ended: 1)
    recovered.battle_token = "next"; recovered.operators = [:]
    let invalidCarry = try gapSession.accept(recovered)
    try expect(invalidCarry == nil && gapState.groupState == "lastObserved" && gapState.gameSeconds == 1 &&
               gapState.totalHealing == 50, "An empty end cannot move a pre-rewind observation to the recovered clock")

    let old = try JSONDecoder().decode(Damage.self, from: Data(#"{"physical":5,"arts":0,"true_damage":0,"elemental":0}"#.utf8))
    try expect(old.healing == nil && old.valid, "Missing legacy healing remains unknown")
    var negativeHealing = healingSample(90, 3, -1)
    var healingRejected = false
    do { try session.accept(negativeHealing) } catch { healingRejected = true }
    try expect(healingRejected && states.last?.totalHealing == 300, "Invalid healing cannot overwrite a valid sample")
    negativeHealing.operators?["char_test_medic"]?.healing = .infinity
    try expect(!negativeHealing.isValid, "Nonfinite healing is rejected")
    session.pause()
    try expect(states.last?.totalHealing == 300 && states.last?.recentHps == nil && states.last?.rows.first?.recentHps == nil,
               "Pause retains healing while clearing recent HPS")
    session.monitoring = true; session.connected = true
    now = 18; try session.accept(healingSample(300, 10, 1000))
    try expect(states.last?.recentHps == nil, "Resume does not compute HPS across an unobserved gap")
    now = 19; try session.accept(healingSample(330, 11, 1200))
    try expect(states.last?.recentHps == 200, "Recent HPS resumes after two observations")
    now = 23; session.refreshHealth()
    try expect(states.last?.phase == "delayed" && states.last?.recentHps == nil && states.last?.totalHealing == 1200,
               "Delayed data clears recent HPS without losing cumulative healing")
    let previousGroup = states.last!.round!
    now = 24; try session.accept(healingSample(360, 12, 50))
    try expect(states.last?.round == previousGroup + 1 && states.last?.totalHealing == 50 && states.last?.recentHps == nil,
               "A healing counter reset starts a new group instead of a negative rate")
    var cleared = healingSample(390, 13, 50, ended: 1); cleared.operators = [:]
    now = 25; try session.accept(cleared)
    try expect(states.last?.totalHealing == 50 && states.last?.groupState == "carriedForward",
               "Empty settlement carries healing with its explicit provenance")
    var mixed = healingSample(30, 1, 0)
    mixed.operators?["char_guard"] = Damage(physical: 100, arts: 0, true_damage: 0, elemental: 0, healing: 0)
    now = 26; try session.accept(mixed)
    try expect(states.last?.totalHealing == 0 && states.last?.averageHps == 0 && states.last?.total == 100,
               "Observed zero healing is distinct from unavailable healing and does not change DPS")
    mixed.frame = 60; mixed.game_seconds = 2; mixed.operators?["char_new_medic"] = Damage(physical: 0, arts: 0, true_damage: 0, elemental: 0, healing: 50)
    now = 27; try session.accept(mixed)
    try expect(states.last?.totalHealing == 50 && states.last?.recentHps == nil,
               "A new healer contributes to totals but needs an observed baseline for recent group HPS")
    mixed.frame = 90; mixed.game_seconds = 3; mixed.operators?["char_guard"]?.healing = nil
    now = 28; try session.accept(mixed)
    try expect(states.last?.totalHealing == nil, "Partial healing availability cannot masquerade as a complete team total")
    var preparation = healingSample(120, 4, 2000); preparation.battle_active = false
    now = 29; try session.accept(preparation)
    try expect(states.last?.phase == "waitingBattle" && states.last?.totalHealing != 2000,
               "Preparation counters never become a live battle")
    var premature = preparation; premature.battle_active = true
    premature.frame = 121; premature.game_seconds = 4.1
    let phantom = try session.accept(premature)
    try expect(phantom == nil && states.last?.phase == "waitingBattle" && states.last?.totalHealing != 2000,
               "A premature active flag cannot create a battle from preparation counters")
    var nextBattle = healingSample(0, 0, 0); nextBattle.battle_active = true; nextBattle.operators = [:]
    now = 30; try session.accept(nextBattle)
    try expect(states.last?.rows.isEmpty == true && states.last?.total == nil,
               "The previous board clears at battle start before the first hit")
    nextBattle.frame = 30; nextBattle.game_seconds = 1
    nextBattle.operators = ["char_test_medic": Damage(physical: 100, arts: 0, true_damage: 0, elemental: 0, healing: 50)]
    now = 31; try session.accept(nextBattle)
    try expect(states.last?.total == 100 && states.last?.totalHealing == 50,
               "The new battle starts from its own observed counters")
    nextBattle.board = OverlayPlacement(level: "level", width: 2, height: 2, units: [])
    let moved = try session.accept(nextBattle)
    try expect(moved == nil && states.last?.board != nil, "A board-only update publishes without recording duplicate counters")
    nextBattle.board = nil
    let removed = try session.accept(nextBattle)
    try expect(removed == nil && states.last?.board == nil, "A missing placement clears a same-tick board")
    var afterGap = nextBattle; afterGap.frame = 600; afterGap.game_seconds = 20
    try session.accept(afterGap)
    try expect(states.last?.recentDps == nil && states.last?.recentHps == nil, "Long gaps invalidate both rates")
    afterGap.frame = 630; afterGap.game_seconds = 21
    try session.accept(afterGap)
    try expect(states.last?.recentDps == 0 && states.last?.recentHps == 0, "Continuous sampling restores both rates")
    let beforePauseCount = states.count
    session.pause()
    try expect(states.count == beforePauseCount + 1, "Pause emits once without duplicating snapshots")

    let tableFile = captureDirectory.appendingPathComponent("operators-disambiguation.json")
    try FileManager.default.createDirectory(at: captureDirectory, withIntermediateDirectories: true)
    try Data(#"{"chars":{"char_002_amiya":{"name":"阿米娅","name_en":"Amiya","profession":"CASTER"},"char_1001_amiya2":{"name":"阿米娅","name_en":"Amiya","profession":"WARRIOR"},"char_143_ghost":{"name":"幽灵鲨","name_en":"Specter","profession":"WARRIOR"}}}"#.utf8).write(to: tableFile)
    let disambiguated = LiveNames(tableURL: tableFile, language: "zh-CN")
    try expect(disambiguated.name("char_002_amiya") == "阿米娅（术师）" && disambiguated.name("char_1001_amiya2") == "阿米娅（近卫）" && disambiguated.name("char_143_ghost") == "幽灵鲨",
               "Shared Chinese names include class labels to match Windows")
    disambiguated.language = "en"
    try expect(disambiguated.name("char_002_amiya") == "Amiya (Caster)" && disambiguated.name("char_1001_amiya2") == "Amiya (Guard)" && disambiguated.name("char_143_ghost") == "Specter",
               "Shared English names include class labels to match Windows")
    try expect(disambiguated.name("char_4166_varkis") == "varkis" && disambiguated.name("char_123_x_y") == "x_y"
               && LiveNames(tableURL: nil, language: "en").name("char_4166_varkis") == "varkis",
               "A missing table or key falls back to codenames in either language")
    let oversized = String(repeating: "中", count: 342)
    let nearLimit = String(repeating: "a", count: 1022)
    try JSONSerialization.data(withJSONObject: ["chars": [
        "char_first": ["name": oversized, "name_en": nearLimit, "profession": "MEDIC"],
        "char_second": ["name": oversized, "profession": "WARRIOR"]
    ]]).write(to: tableFile)
    let bounded = LiveNames(tableURL: tableFile, language: "zh-CN")
    try expect(bounded.name("char_first") == "char_first", "Oversized UTF-8 names fall back to IDs")
    bounded.language = "en"
    try expect(bounded.name("char_first") == "char_first", "The limit includes profession suffixes")
    var large = states.last!
    var row = large.rows[0]; row.name = String(repeating: "\\", count: 512)
    large.rows = Array(repeating: row, count: 128)
    let compact = try LiveWriter.encodedFrame(large)
    try expect(compact != nil && compact!.count < 256 * 1024, "Escaped display names cannot drop the entire feed")
    // Coalesce only within one group, even if the output pipe is still busy.
    var pending = PendingLiveFrames()
    pending.append(round: 1, data: Data([1]))
    pending.append(round: 1, data: Data([2]))
    pending.append(round: nil, data: Data([3]))
    pending.append(round: 2, data: Data([4]))
    pending.append(round: nil, data: Data([5]))
    try expect(pending.take() == Data([2]) && pending.take() == Data([4]) &&
               pending.take() == Data([5]) && pending.take() == nil,
               "The last correction precedes the next battle and the final empty transition")
    for (seconds, total) in [(2.0, 149.0), (2, 150), (2.5, 155), (3, 160)] {
        let end = LivePresentation(phase: "ended", gameSeconds: seconds, round: 2, groupState: "ended", total: total)
        pending.append(round: end.round, data: try JSONEncoder().encode(end), endedAt: end.gameSeconds)
    }
    pending.append(round: 3, data: Data([6]))
    let drained = try [pending.take(), pending.take()].compactMap { data in
        try data.map { try JSONDecoder().decode(LivePresentation.self, from: $0) }
    }
    try expect(drained.map(\.total) == [150, 160] && drained.map(\.gameSeconds) == [2, 3] &&
               pending.take() == Data([6]) && pending.take() == nil,
               "A blocked writer keeps the same-clock peak correction before the latest end and next group")
    for i in 1...21 { pending.append(round: i, data: Data([UInt8(i)])) }
    try expect(pending.take() == Data([2]), "A blocked feed retains at most 20 distinct rounds")

    let joined = DamageHistory()
    var pair = sample(30, 1, 100)
    pair.operators?["char_4166_varkis"]?.healing = 25
    joined.observe(pair)
    pair.frame = 60; pair.game_seconds = 2
    pair.operators?["char_4166_varkis"]?.physical = 300
    pair.operators?["char_new"] = Damage(physical: 500, arts: 0, true_damage: 0, elemental: 0, healing: 50)
    joined.observe(pair)
    try expect(joined.recentDPS() == nil && joined.recentHPS() == nil &&
               joined.recentDPS(for: "char_4166_varkis") == 200 && joined.recentDPS(for: "char_new") == nil,
               "An arrival cannot supply a zero baseline or interrupt existing operator rates")
    pair.frame = 80; pair.game_seconds = 2.5
    pair.operators?["char_new"]?.healing = 75
    joined.observe(pair)
    try expect(joined.recentHPS() == nil, "A partial second is insufficient for a new roster")
    pair.frame = 90; pair.game_seconds = 3
    pair.operators?["char_new"]?.physical = 550
    joined.observe(pair)
    try expect(joined.recentDPS() == 50 && joined.recentHPS() == 25 &&
               joined.recentDPS(for: "char_4166_varkis") == 100 && joined.recentHPS(for: "char_new") == 25,
               "Team and new operator rates resume after a measured second with independent windows")

    let timer = Timer(timeInterval: 1, repeats: true) { _ in }
    session.timer = timer; session.preparing = true; session.resume()
    try expect(timer.isValid && session.timer === timer, "Resume during preparation preserves the polling timer")
    timer.invalidate()
    session.fail(LiveDiagnostic.lockAccess)
    try expect(states.last?.diagnostic == .lockAccess && states.last?.detail == nil &&
               LiveDiagnostic.readerExit(74) == .lockAccess && LiveDiagnostic.readerExit(75) == .collectorBusy,
               "Authored failures use separate diagnostic keys")
    try expect(LiveDiagnostic.lockAccess.message(chinese: true) != LiveDiagnostic.lockAccess.message(chinese: false),
               "Native diagnostics follow the widget language")
    print("Native bridge: \(count) assertions passed; synthetic fixtures only")
} catch { fputs("\(error)\n", stderr); exit(1) }
