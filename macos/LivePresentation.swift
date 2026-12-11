import Foundation

struct LiveRow: Codable {
    let id: String
    let name: String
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

struct LivePresentation: Codable {
    var phase = "starting"
    var detail: String?
    var revision = 0
    var observedAt: Double?
    var gameSeconds: Double?
    var round: Int?
    var groupState: String?
    var total: Double?
    var averageDps: Double?
    var totalHealing: Double?
    var averageHps: Double?
    var recentHps: Double?
    var rows: [LiveRow] = []
    var board: OverlayPlacement?
}

// Presentation names never determine whether a damage observation is accepted.
final class LiveNames {
    private let fallback: [String: String]
    private let table: [String: [String: Any]]
    var language: String

    init(resources: URL, tableURL: URL?, language: String) {
        self.language = language
        fallback = (try? Data(contentsOf: resources.appendingPathComponent("operator-names.json")))
            .flatMap { try? JSONDecoder().decode([String: String].self, from: $0) } ?? [:]
        let raw = tableURL.flatMap { try? Data(contentsOf: $0) }
            .flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] }?["chars"]
            as? [String: Any] ?? [:]
        table = raw.compactMapValues { $0 as? [String: Any] }
    }

    func name(_ id: String) -> String {
        let entry = table[id]
        if language == "en", let value = entry?["name_en"] as? String, !value.isEmpty { return value }
        if let value = entry?["name"] as? String, !value.isEmpty { return value }
        return fallback[id] ?? id
    }
}

func livePresentation(history: DamageHistory, phase: String, detail: String?, revision: Int,
                      observedAt: Double?, names: LiveNames) -> LivePresentation {
    var value = LivePresentation(phase: phase, detail: detail, revision: revision, observedAt: observedAt)
    guard let round = history.display, let operators = round.last.operators,
          let seconds = round.last.game_seconds else { return value }
    let total = operators.values.reduce(0) { $0 + $1.total }
    value.round = round.number
    value.gameSeconds = seconds
    if phase == "live", let board = round.last.board, board.valid { value.board = board }
    value.total = total
    value.averageDps = seconds > 0 ? total / seconds : nil
    value.totalHealing = totalHealing(operators)
    value.averageHps = seconds > 0 ? value.totalHealing.map { $0 / seconds } : nil
    value.recentHps = phase == "live" ? history.recentHPS() : nil
    value.groupState = round.last.ended == 1
        ? (round.countersCarriedForward ? "carriedForward" : "ended")
        : (history.current == nil ? "lastObserved" : "active")
    value.rows = operators.map { id, damage in
        LiveRow(id: id, name: names.name(id), total: damage.total,
                averageDps: seconds > 0 ? damage.total / seconds : nil,
                recentDps: phase == "live" ? history.recentDPS(for: id) : nil,
                healing: damage.healing, averageHps: history.averageHPS(for: id),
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

// At most nine fields. Coalescing must not stamp an old position with a newer form revision.
struct PendingOverlayLayouts {
    private var fields: [String: [String: (revision: UInt64, value: Double)]] = [:]

    mutating func append(_ revision: UInt64, _ id: String, _ values: [String: Double]) {
        guard ["meter", "status", "curve"].contains(id) else { return }
        for (key, value) in values where ["x", "y", "scale"].contains(key) && value.isFinite {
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

// One in-flight write, one latest state and bounded layouts: no growing render backlog.
final class LiveWriter {
    private let lock = NSLock()
    private var pending: Data?
    private var layouts = PendingOverlayLayouts()
    private var writing = false
    var failed: (() -> Void)?

    func send(_ value: LivePresentation) {
        guard var data = try? JSONEncoder().encode(value), data.count < 256 * 1024 else { return }
        data.append(10)
        lock.lock(); pending = data
        let start = !writing; writing = true; lock.unlock()
        if start { DispatchQueue.global(qos: .utility).async { self.drain() } }
    }

    func layout(_ revision: UInt64, _ id: String, _ values: [String: Double]) {
        lock.lock(); layouts.append(revision, id, values)
        let start = !writing; writing = true; lock.unlock()
        if start { DispatchQueue.global(qos: .utility).async { self.drain() } }
    }

    private func drain() {
        while true {
            lock.lock()
            let data: Data
            if let layout = layouts.take(), let json = try? JSONEncoder().encode(layout) {
                var line = Data("layout ".utf8); line.append(json); line.append(10); data = line
            } else if let value = pending {
                data = value; pending = nil
            } else { writing = false; lock.unlock(); return }
            lock.unlock()
            do { try FileHandle.standardOutput.write(contentsOf: data) }
            catch { DispatchQueue.main.async { self.failed?() }; return }
        }
    }
}
