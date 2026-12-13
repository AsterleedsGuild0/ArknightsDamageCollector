import Foundation

struct Damage: Codable, Equatable {
    var physical: Double
    var arts: Double
    var true_damage: Double
    var elemental: Double
    var healing: Double? = nil
    var total: Double { physical + arts + true_damage + elemental }
    var valid: Bool {
        ([physical, arts, true_damage, elemental] + (healing.map { [$0] } ?? [])).allSatisfy { $0.isFinite && $0 >= 0 && $0 <= 1e15 }
    }
    func contains(_ earlier: Damage) -> Bool {
        physical >= earlier.physical && arts >= earlier.arts && true_damage >= earlier.true_damage && elemental >= earlier.elemental
            && (healing.flatMap { current in earlier.healing.map { current >= $0 } } ?? true)
    }
}

struct Sample: Codable {
    var status: String
    var reason: String?
    var layout: String?
    var battle_token: String?
    var frame: Int?
    var game_seconds: Double?
    var ended: Int?
    var operators: [String: Damage]?
    var observed_epoch: Double
    var board: OverlayPlacement? = nil
    var battle_active: Bool? = nil
    // The optional placement check observed a break after the accepted counters.
    var interrupted_after: Bool? = nil
    // A confirmed rewind also rules out settlement from the previous counters.
    var reset_after: Bool? = nil
    var positive: Bool {
        operators?.values.contains { $0.total > 0 || ($0.healing ?? 0) > 0 } == true
    }
    var isValid: Bool {
        guard status == "live", let frame = frame, frame >= 0,
              let seconds = game_seconds, seconds.isFinite, seconds >= 0,
              let operators = operators, operators.count <= 128,
              observed_epoch.isFinite, observed_epoch >= 0,
              ended == 0 || ended == 1 else { return false }
        return operators.allSatisfy { $0.key.hasPrefix("char_") && $0.key.utf8.count <= 256 && $0.value.valid }
    }
}

struct OverlayUnit: Codable, Equatable {
    let key: String
    let col: Int
    let row: Int
    let height: Int
    // An absent attestation is normal for the 2.8.01 side-only board.
    // It cannot associate this unit with the local player's deployed card.
    var verifiedLocal: Bool? = nil
}

struct OverlayPlacement: Codable, Equatable {
    let level: String
    let width: Int
    let height: Int
    let units: [OverlayUnit]
    var valid: Bool {
        !level.isEmpty && level.utf8.count <= 256 && (1...256).contains(width) && (1...256).contains(height)
            && units.count <= 128 && units.allSatisfy {
                $0.verifiedLocal == true && $0.key.hasPrefix("char_") && $0.key.utf8.count <= 110 && (0..<width).contains($0.col)
                    && (0..<height).contains($0.row) && (0...1).contains($0.height)
            }
    }
}

struct DamageRound {
    let number: Int
    var last: Sample
    var completed: Bool
    var countersCarriedForward = false

    // A carried settlement has no measurement at the reported endpoint.
    func average(_ total: Double?) -> Double? {
        guard !countersCarriedForward, let seconds = last.game_seconds, seconds > 0,
              let total = total else { return nil }
        return total / seconds
    }
}

// Game-time DPS: cumulative damage / seconds since the battle clock began.
// Preparation time is excluded by the game's clock reset. Never sum snapshots.
final class DamageHistory {
    private(set) var current: DamageRound?
    private(set) var completed: [DamageRound] = []
    private(set) var boundary = false
    private var previous: Sample?
    private var nextNumber = 1
    private var recent: [Sample] = []
    // Local presentation continuity only. This is not the Windows collector's poll sequence.
    private(set) var rateSegment = 0
    // Preparation or a cleared counter set may precede a late settlement.
    private var pendingNumber: Int?
    private var preparation: Sample?
    private var resetDuringPreparation = false
    private var resetPending = false
    private(set) var waitingForBattle = false
    private var awaitingCounters = false
    var display: DamageRound? { awaitingCounters ? nil : (current ?? completed.last) }

    private func reset(_ sample: Sample, since old: Sample) -> Bool {
        sample.battle_token != old.battle_token || sample.frame! < old.frame! || sample.game_seconds! < old.game_seconds!
    }

    @discardableResult func observe(_ sample: Sample) -> Bool {
        if sample.status == "waiting" {
            if sample.reason == "no_character_stats" {
                // The table can disappear for a tick without a change of battle.
                suspendRecent()
                current?.last.board = nil
                return false
            }
            disconnect()
            waitingForBattle = true
            return false
        }
        guard sample.isValid else { return false }
        // The previous counters were accepted before a confirmed rewind. Preserve
        // their original endpoint, even if the clock has since caught up.
        if resetPending { disconnect() }
        defer {
            resetPending = sample.reset_after == true
            if resetPending || sample.interrupted_after == true { suspendRecent() }
        }
        let hasCounters = sample.positive
        if sample.battle_active == false && sample.ended != 1 {
            if let old = previous ?? completed.last?.last, reset(sample, since: old) {
                resetDuringPreparation = true
                pendingNumber = nil
            } else if let number = current?.number { pendingNumber = number }
            finish()
            previous = sample
            preparation = sample
            waitingForBattle = true
            return false
        }
        if sample.battle_active == true && sample.ended != 1 && waitingForBattle {
            // The active flag can change before the clock and counters reset.
            // A reset during preparation retires the old display immediately
            // on activation. Its positive preparation rows may still be stale.
            if resetDuringPreparation { awaitingCounters = true }
            if let prep = preparation, !reset(sample, since: previous ?? prep) {
                previous = sample
                if !resetDuringPreparation && sample.operators!.isEmpty { return false }
                // Only stale positive rows can be a replay of the old group.
                // A measured zero is a reset even when the clock advances.
                if hasCounters {
                    if prep.operators == sample.operators { return false }
                    if pendingNumber != nil, let prior = completed.last?.last, !reset(sample, since: prior),
                       prior.operators == sample.operators { return false }
                }
            }
            finish()
            previous = nil; pendingNumber = nil; awaitingCounters = true
        }
        waitingForBattle = false
        preparation = nil
        resetDuringPreparation = false
        if let old = previous {
            if reset(sample, since: old) {
                finish()
                pendingNumber = nil
                if sample.battle_active == true && sample.ended != 1 { awaitingCounters = true }
            } else if old.frame == sample.frame && old.game_seconds == sample.game_seconds &&
                        old.operators == sample.operators && old.ended == sample.ended &&
                        old.battle_active == sample.battle_active {
                // Placement is optional and can disappear independently of the counters.
                current?.last.board = sample.board
                return false
            }
        }
        if previous == nil && sample.battle_active == true && sample.ended == 0 {
            // Reattaching can start mid-battle with no preceding preparation.
            awaitingCounters = true
        }
        previous = sample
        if sample.ended == 0 && sample.operators!.isEmpty {
            // Keep this tick for reset detection, but leave the last measured
            // counters and their timestamp intact until observations resume.
            suspendRecent()
            current?.last.board = sample.board
            return false
        }
        if sample.ended == 0 && !hasCounters {
            // A populated all-zero table is a measured reset. Unlike an empty
            // table it cannot carry counters or correct the preceding group.
            finish()
            pendingNumber = nil
            awaitingCounters = true
            return false
        }
        let pending = completed.last.flatMap { $0.number == pendingNumber ? $0 : nil }
        var value = sample
        let carried = sample.operators!.isEmpty && sample.ended == 1
        if carried {
            guard let last = current ?? pending, last.last.ended != 1 else { return false }
            value.operators = last.last.operators
        }
        if let pending = pending, sample.ended == 1 {
            // The game clock may continue while other players finish. Keep the
            // local endpoint unless the counters change or replace a carried value.
            if pending.last.ended == 1 && !pending.countersCarriedForward &&
                pending.last.operators == value.operators { return false }
            completed[completed.count - 1] = DamageRound(number: pending.number, last: value,
                completed: true, countersCarriedForward: carried)
            return true
        }
        if pending?.last.ended == 1 { return false }
        if !hasCounters && !carried && current == nil { return false }
        pendingNumber = nil
        if let old = current?.last, sample.ended != 1 {
            for (key, damage) in old.operators! {
                if sample.operators![key]?.contains(damage) != true { finish(); break }
            }
        }
        if current == nil {
            current = DamageRound(number: nextNumber, last: value, completed: false, countersCarriedForward: carried)
            nextNumber += 1; recent.removeAll(); boundary = false; awaitingCounters = false
        } else { current!.last = value; current!.countersCarriedForward = carried }
        if let last = recent.last {
            if sample.game_seconds! - last.game_seconds! > 3 {
                suspendRecent()
            } else if sample.game_seconds == last.game_seconds {
                recent.removeLast()
            }
        }
        recent.append(value)
        // Keep the nearest observation at or before the five-second boundary, as on Windows.
        while recent.count > 2 && recent[1].game_seconds! <= sample.game_seconds! - 5 { recent.removeFirst() }
        if recent.count > 64 { recent.removeFirst(recent.count - 64) }
        if sample.ended == 1 {
            let number = current!.number
            finish(); pendingNumber = number
        }
        return true
    }

    func finish() {
        if var value = current {
            value.completed = true; completed.append(value)
            if completed.count > 50 { completed.removeFirst() }
        }
        current = nil; recent.removeAll(); boundary = true
    }

    func disconnect() {
        finish(); previous = nil; pendingNumber = nil; preparation = nil; waitingForBattle = false
        resetDuringPreparation = false; resetPending = false
    }
    func suspendRecent() {
        guard !recent.isEmpty else { return }
        rateSegment += 1
        recent.removeAll()
    }
    func averageDPS(for id: String) -> Double? {
        guard let round = display else { return nil }
        return round.average(round.last.operators?[id]?.total)
    }
    func recentDPS(for id: String? = nil) -> Double? {
        guard current != nil, let first = recent.first, let last = recent.last,
              let t0 = first.game_seconds, let t1 = last.game_seconds, t1 - t0 >= 1,
              let startRows = first.operators, let endRows = last.operators else { return nil }
        if let id = id {
            guard let end = endRows[id], let start = startRows[id], end.contains(start) else { return nil }
            return (end.total - start.total) / (t1 - t0)
        }
        // A newly appearing operator needs its own observed baseline before contributing.
        guard !endRows.isEmpty, Set(startRows.keys) == Set(endRows.keys) else { return nil }
        let start = startRows.values.reduce(0) { $0 + $1.total }
        let end = endRows.values.reduce(0) { $0 + $1.total }
        guard end >= start else { return nil }
        return (end - start) / (t1 - t0)
    }

    func recentHPS(for id: String? = nil) -> Double? {
        guard current != nil, let last = recent.last, let endRows = last.operators,
              let t1 = last.game_seconds else { return nil }
        // Legacy samples can lose healing alone. Use only the continuous suffix
        // for this metric, keeping damage and other operators' histories intact.
        let missing = recent.lastIndex { sample in
            guard let rows = sample.operators else { return true }
            if let id = id { return rows[id].map { $0.healing == nil } ?? false }
            return rows.values.contains { $0.healing == nil }
        }
        let startIndex = missing.map { $0 + 1 } ?? 0
        guard startIndex < recent.count, let t0 = recent[startIndex].game_seconds,
              t1 - t0 >= 1, let startRows = recent[startIndex].operators else { return nil }
        if let id = id {
            guard let start = startRows[id]?.healing, let end = endRows[id]?.healing, end >= start else { return nil }
            return (end - start) / (t1 - t0)
        }
        // A newly appearing operator needs its own observed baseline before contributing.
        guard Set(startRows.keys) == Set(endRows.keys),
              let start = totalHealing(startRows), let end = totalHealing(endRows), end >= start else { return nil }
        return (end - start) / (t1 - t0)
    }
}

func totalHealing(_ operators: [String: Damage]) -> Double? {
    guard !operators.isEmpty, operators.values.allSatisfy({ $0.healing != nil }) else { return nil }
    return operators.values.reduce(0) { $0 + $1.healing! }
}

// Match the shared GUI's ordered BCP 47 selection, including explicit script priority.
func prefersSimplifiedChinese(_ preferred: [String] = Locale.preferredLanguages) -> Bool {
    for tag in preferred {
        let parts = tag.lowercased().split(omittingEmptySubsequences: false) { $0 == "-" || $0 == "_" }
        if parts.first == "en" { return false }
        guard parts.first == "zh" else { continue }
        let subtags = parts.dropFirst()
        if let script = subtags.first(where: { $0.count == 4 }) {
            if script != "hant" { return true }
        } else if !subtags.contains(where: { ["tw", "hk", "mo"].contains($0) }) {
            return true
        }
    }
    return false
}

private let operatorNames: [String: String] = {
    guard let url = Bundle.main.url(forResource: "operator-names", withExtension: "json"),
          let data = try? Data(contentsOf: url),
          let names = try? JSONDecoder().decode([String: String].self, from: data) else { return [:] }
    return names
}()
func operatorCodename(_ id: String) -> String {
    let parts = id.split(separator: "_", maxSplits: 2, omittingEmptySubsequences: false)
    return parts.count == 3 && !parts[2].isEmpty ? String(parts[2]) : id
}
func operatorName(_ id: String) -> String { operatorNames[id] ?? operatorCodename(id) }
