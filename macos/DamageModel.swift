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
    var isValid: Bool {
        guard status == "live", let frame = frame, frame >= 0,
              let seconds = game_seconds, seconds.isFinite, seconds >= 0,
              let operators = operators, operators.count <= 128,
              observed_epoch.isFinite, observed_epoch >= 0,
              ended == 0 || ended == 1 else { return false }
        return operators.allSatisfy { $0.key.hasPrefix("char_") && $0.value.valid }
    }
}

struct OverlayUnit: Codable, Equatable {
    let key: String
    let col: Int
    let row: Int
    let height: Int
}

struct OverlayPlacement: Codable, Equatable {
    let level: String
    let width: Int
    let height: Int
    let units: [OverlayUnit]
    var valid: Bool {
        !level.isEmpty && level.count <= 256 && (1...256).contains(width) && (1...256).contains(height)
            && units.count <= 128 && units.allSatisfy {
                $0.key.hasPrefix("char_") && $0.key.count <= 110 && (0..<width).contains($0.col)
                    && (0..<height).contains($0.row) && (0...1).contains($0.height)
            }
    }
}

struct DamageRound {
    let number: Int
    var last: Sample
    var completed: Bool
    var countersCarriedForward = false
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
    private var settlementNumber: Int?
    private var awaitingCounters = false
    var display: DamageRound? { awaitingCounters ? nil : (current ?? completed.last) }

    func beginBattle() {
        finish(); previous = nil; settlementNumber = nil; awaitingCounters = true
    }

    @discardableResult func observe(_ sample: Sample) -> Bool {
        if sample.status == "waiting" {
            finish()
            previous = nil
            settlementNumber = nil
            return false
        }
        guard sample.isValid else { return false }
        var value = sample
        if let old = previous {
            if old.battle_token == sample.battle_token && old.frame == sample.frame &&
                old.game_seconds == sample.game_seconds && old.operators == sample.operators && old.ended == sample.ended { return false }
            if old.battle_token != sample.battle_token || sample.frame! < old.frame! || sample.game_seconds! < old.game_seconds! {
                finish()
                settlementNumber = nil
            }
        }
        previous = sample
        let settled = completed.last.flatMap { $0.number == settlementNumber ? $0 : nil }
        let oldRound = current ?? settled
        var carried = false
        if sample.operators!.isEmpty, sample.ended == 1, let old = oldRound {
            value.operators = old.last.operators
            carried = true
        }
        let positive = value.operators!.values.contains { $0.total > 0 || ($0.healing ?? 0) > 0 }
        if !positive {
            // A cleared table must never overwrite the last observed totals.
            if current != nil { finish() }
            settlementNumber = nil
            return false
        }
        if let old = oldRound?.last {
            for (key, value) in old.operators! {
                if sample.operators![key].map({ !$0.contains(value) }) ?? true {
                    if carried { break }
                    finish(); settlementNumber = nil; break
                }
            }
        }
        if let settled = settled, settlementNumber == settled.number {
            // A later settlement snapshot corrects the same round. A stale
            // non-ended snapshot cannot reopen an already settled round.
            guard sample.ended == 1 else { return false }
            if carried && !settled.countersCarriedForward { return false }
            completed[completed.count-1].last = value
            completed[completed.count-1].countersCarriedForward = carried
            return true
        }
        if current == nil {
            current = DamageRound(number: nextNumber, last: value, completed: false, countersCarriedForward: carried)
            nextNumber += 1; recent.removeAll(); boundary = false; awaitingCounters = false
        } else { current!.last = value; current!.countersCarriedForward = carried }
        recent.append(value)
        // Keep the nearest observation at or before the five-second boundary, as on Windows.
        while recent.count > 2 && recent[1].game_seconds! <= sample.game_seconds! - 5 { recent.removeFirst() }
        if recent.count > 64 { recent.removeFirst(recent.count - 64) }
        if sample.ended == 1 {
            let number = current!.number
            finish(); settlementNumber = number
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

    func disconnect() { finish(); previous = nil; settlementNumber = nil }
    func suspendRecent() { recent.removeAll() }
    func averageDPS(for id: String) -> Double {
        guard let s = display?.last, let damage = s.operators?[id], let seconds = s.game_seconds, seconds > 0 else { return 0 }
        return damage.total / seconds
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

    func averageHPS(for id: String) -> Double? {
        guard let sample = display?.last, let healing = sample.operators?[id]?.healing,
              let seconds = sample.game_seconds, seconds > 0 else { return nil }
        return healing / seconds
    }

    func recentHPS(for id: String? = nil) -> Double? {
        guard current != nil, let first = recent.first, let last = recent.last,
              let t0 = first.game_seconds, let t1 = last.game_seconds, t1 - t0 >= 1,
              let startRows = first.operators, let endRows = last.operators else { return nil }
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

private let operatorNames: [String: String] = {
    guard let url = Bundle.main.url(forResource: "operator-names", withExtension: "json"),
          let data = try? Data(contentsOf: url),
          let names = try? JSONDecoder().decode([String: String].self, from: data) else { return [:] }
    return names
}()
func operatorName(_ id: String) -> String { operatorNames[id] ?? id }
