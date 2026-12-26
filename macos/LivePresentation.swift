import Foundation

struct LiveRow: Codable, Equatable {
    let id: String
    var name: String
    let total: Double
    let averageDps: Double?
    var recentDps: Double?
    let healing: Double?
    let averageHps: Double?
    var recentHps: Double?
    let physical: Double
    let arts: Double
    let trueDamage: Double
    let elemental: Double
    let share: Double
}

struct LivePresentation: Codable, Equatable {
    var phase = "starting"
    var detail: String?
    var diagnostic: LiveDiagnostic?
    var revision = 0
    var observedAt: Double?
    var gameSeconds: Double?
    var round: Int?
    var groupState: String?
    var rateSegment: Int?
    var total: Double?
    var averageDps: Double?
    var recentDps: Double?
    var totalHealing: Double?
    var averageHps: Double?
    var recentHps: Double?
    var rows: [LiveRow] = []
    var board: OverlayPlacement?
}

// Presentation names never determine whether a damage observation is accepted.
final class LiveNames {
    private static let classes: [String: (String, String)] = [
        "PIONEER": ("先锋", "Vanguard"), "WARRIOR": ("近卫", "Guard"),
        "TANK": ("重装", "Defender"), "SNIPER": ("狙击", "Sniper"),
        "CASTER": ("术师", "Caster"), "MEDIC": ("医疗", "Medic"),
        "SUPPORT": ("辅助", "Supporter"), "SPECIAL": ("特种", "Specialist"),
    ]

    private let resolved: [String: (zh: String, en: String)]
    var language: String

    init(tableURL: URL?, language: String) {
        self.language = language
        let raw = tableURL.flatMap { try? Data(contentsOf: $0) }
            .flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] }?["chars"]
            as? [String: Any] ?? [:]
        var entries: [(key: String, zh: String, en: String, profession: String?)] = []
        var professionsByName: [String: Set<String>] = [:]
        for (key, value) in raw where key.hasPrefix("char_") {
            guard let item = value as? [String: Any],
                  let zh = item["name"] as? String, !zh.isEmpty else { continue }
            let en = (item["name_en"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? zh
            let profession = (item["profession"] as? String).flatMap { $0.isEmpty ? nil : $0 }
            entries.append((key, zh, en, profession))
            professionsByName[zh, default: []].insert(profession ?? "")
        }
        let shared = Set(professionsByName.filter { $0.value.count > 1 }.keys)
        var names: [String: (zh: String, en: String)] = [:]
        for entry in entries {
            if shared.contains(entry.zh), let code = entry.profession, let label = Self.classes[code] {
                names[entry.key] = ("\(entry.zh)（\(label.0)）", "\(entry.en) (\(label.1))")
            } else {
                names[entry.key] = (entry.zh, entry.en)
            }
        }
        resolved = names
    }

    func name(_ id: String) -> String {
        let name = resolved[id].map { language == "en" ? $0.en : $0.zh }
            ?? operatorCodename(id)
        // Bound the final label (including profession) and JSON escaping overhead.
        guard !name.isEmpty, name.utf8.count <= 1024,
              !name.unicodeScalars.contains(where: { CharacterSet.controlCharacters.contains($0) }) else { return operatorCodename(id) }
        return name
    }
}

func livePresentation(history: DamageHistory, phase: String, detail: String?, diagnostic: LiveDiagnostic? = nil, revision: Int,
                      observedAt: Double?, names: LiveNames) -> LivePresentation {
    var value = LivePresentation(phase: phase, detail: detail, diagnostic: diagnostic, revision: revision, observedAt: observedAt)
    guard let round = history.display, let operators = round.last.operators,
          let seconds = round.last.game_seconds else { return value }
    let total = operators.values.reduce(0) { $0 + $1.total }
    value.round = round.number
    value.rateSegment = history.rateSegment
    value.gameSeconds = seconds
    if phase == "live", let board = round.last.board, board.valid { value.board = board }
    value.total = total
    value.averageDps = round.average(total)
    value.recentDps = phase == "live" ? history.recentDPS() : nil
    value.totalHealing = totalHealing(operators)
    value.averageHps = round.average(value.totalHealing)
    value.recentHps = phase == "live" ? history.recentHPS() : nil
    value.groupState = round.last.ended == 1
        ? (round.countersCarriedForward ? "carriedForward" : "ended")
        : (history.current == nil ? "lastObserved" : "active")
    value.rows = operators.map { id, damage in
        LiveRow(id: id, name: names.name(id), total: damage.total,
                averageDps: round.average(damage.total),
                recentDps: phase == "live" ? history.recentDPS(for: id) : nil,
                healing: damage.healing, averageHps: round.average(damage.healing),
                recentHps: phase == "live" ? history.recentHPS(for: id) : nil,
                physical: damage.physical, arts: damage.arts, trueDamage: damage.true_damage,
                elemental: damage.elemental, share: total > 0 ? damage.total / total : 0)
    }.sorted { $0.total == $1.total ? $0.id < $1.id : $0.total > $1.total }
    return value
}

struct OverlayLayoutReport: Codable {
    let revision: UInt64
    let layout: [String: [String: Double]]
}

// At most five fields per widget. Keep each change at its own form revision.
struct PendingOverlayLayouts {
    private var fields: [String: [String: (revision: UInt64, value: Double)]] = [:]

    mutating func append(_ revision: UInt64, _ id: String, _ values: [String: Double]) {
        guard ["meter", "status", "curve"].contains(id) else { return }
        for (key, value) in values where ["x", "y", "scale", "dock", "dockY"].contains(key) && value.isFinite {
            fields[id, default: [:]][key] = (revision, value)
        }
    }

    mutating func take() -> OverlayLayoutReport? {
        guard let revision = fields.values.flatMap({ $0.values.map(\.revision) }).min() else { return nil }
        var layout: [String: [String: Double]] = [:]
        for (id, coordinates) in fields {
            for (key, entry) in coordinates where entry.revision == revision {
                layout[id, default: [:]][key] = entry.value
                fields[id]?.removeValue(forKey: key)
            }
            if fields[id]?.isEmpty == true { fields.removeValue(forKey: id) }
        }
        return OverlayLayoutReport(revision: revision, layout: layout)
    }
}

// Coalesce redraws within a round. A busy pipe must still deliver its last
// observation before the next round (or a no-rows transition) replaces it.
struct PendingLiveFrames {
    private struct Frame {
        let round: Int?
        let endedAt: Double?
        let data: Data
        var correction: Data?
    }
    private var frames: [Frame] = []

    mutating func append(round: Int?, data: Data, endedAt: Double? = nil) {
        var frame = Frame(round: round, endedAt: endedAt, data: data)
        if let last = frames.last, last.round == nil || last.round == round {
            frames.removeLast()
            // The first measured end can invalidate the last plotted peak.
            // Keep that correction ahead of later endpoints, bounded to one
            // additional payload per retained round.
            if round != nil && last.round == round {
                frame.correction = last.correction
                if frame.correction == nil, let seconds = last.endedAt, seconds != endedAt {
                    frame.correction = last.data
                }
            }
        }
        frames.append(frame)
        // The dashboard holds the current group and up to 19 prior results.
        if frames.count > 20 { frames.removeFirst() }
    }

    mutating func take() -> Data? {
        guard let first = frames.first else { return nil }
        if let correction = first.correction {
            frames[0].correction = nil
            return correction
        }
        return frames.removeFirst().data
    }
}

final class LiveWriter {
    private let condition = NSCondition()
    private var pending = PendingLiveFrames()
    private var layouts = PendingOverlayLayouts()
    private var writing = false
    private var closed = false
    var failed: (() -> Void)?

    static func encodedFrame(_ value: LivePresentation) throws -> Data? {
        let encoder = JSONEncoder()
        let data = try encoder.encode(value)
        if data.count < 256 * 1024 { return data }
        var compact = value
        for index in compact.rows.indices { compact.rows[index].name = compact.rows[index].id }
        let fallback = try encoder.encode(compact)
        return fallback.count < 256 * 1024 ? fallback : nil
    }

    func send(_ value: LivePresentation) {
        guard var data = try? Self.encodedFrame(value) else { return }
        data.append(10)
        condition.lock()
        guard !closed else { condition.unlock(); return }
        pending.append(round: value.round, data: data, endedAt: value.groupState == "ended" ? value.gameSeconds : nil)
        let start = !writing; writing = true
        condition.unlock()
        if start { DispatchQueue.global(qos: .utility).async { self.drain() } }
    }

    func layout(_ revision: UInt64, _ id: String, _ values: [String: Double]) {
        condition.lock()
        guard !closed else { condition.unlock(); return }
        layouts.append(revision, id, values)
        let start = !writing; writing = true
        condition.unlock()
        if start { DispatchQueue.global(qos: .utility).async { self.drain() } }
    }

    /// Rejects new messages and waits briefly for queued layouts and the active write to finish.
    func finish(timeout: TimeInterval = 0.5) {
        let deadline = Date().addingTimeInterval(timeout)
        condition.lock()
        closed = true
        while writing && Date() < deadline {
            condition.wait(until: deadline)
        }
        condition.unlock()
    }

    private func drain() {
        while true {
            condition.lock()
            let data: Data
            if let layout = layouts.take(), let json = try? JSONEncoder().encode(layout) {
                var line = Data("layout ".utf8); line.append(json); line.append(10); data = line
            } else if let value = pending.take() {
                data = value
            } else {
                writing = false; condition.broadcast(); condition.unlock(); return
            }
            condition.unlock()
            do { try FileHandle.standardOutput.write(contentsOf: data) }
            catch {
                condition.lock()
                writing = false; closed = true; condition.broadcast()
                condition.unlock()
                DispatchQueue.main.async { self.failed?() }
                return
            }
        }
    }
}
