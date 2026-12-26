import Foundation

struct OverlayPoint {
    let seconds: Double
    let rows: [LiveRow]
    let recentDps: Double?
    let recentHps: Double?
}

struct OverlaySeries {
    let id: String
    let name: String
    let slot: Int
    // A missing rate is a gap, not zero and not a line connecting across paused collection.
    var points: [(Double, Double?)]
}

final class OverlayHistory {
    private(set) var latest = LivePresentation()
    private(set) var points: [OverlayPoint] = []
    private var endedAt: Double?
    // Palette indices outlive the rolling samples and the current wave.
    private var damageColors: [String: Int] = [:]
    private var healingColors: [String: Int] = [:]

    func observe(_ value: LivePresentation, now: Double) {
        let observed = value
        var value = value
        let changedRound = value.round != latest.round
        let clockReset = (value.gameSeconds ?? 0) < (latest.gameSeconds ?? 0)
        if changedRound || clockReset { points.removeAll(); endedAt = nil }
        let interrupted = value.rateSegment != latest.rateSegment
        if interrupted { points.removeAll() }
        if value.round != nil, !changedRound, !clockReset, !interrupted,
           value.groupState != "carriedForward", value.groupState != "active",
           ["waitingBattle", "waitingDamage", "ended"].contains(value.phase) {
            // Retain the last measured rolling rates in the labelled previous result
            // between battles, without presenting them as ongoing collection.
            let previous = Dictionary(latest.rows.map { ($0.id, $0) }, uniquingKeysWith: { _, last in last })
            // Replacing the counters at the measured tick also supersedes
            // the rates derived from those counters, even with the same id.
            let corrected = value.gameSeconds == latest.gameSeconds && value.groupState == "ended"
            let rosterChanged = value.rows.count != previous.count || value.rows.contains { previous[$0.id] == nil }
            var keepDps = !corrected || (!rosterChanged && value.total == latest.total)
            var keepHps = !corrected || (!rosterChanged && value.totalHealing == latest.totalHealing)
            for index in value.rows.indices {
                let row = previous[value.rows[index].id]
                if corrected && row?.total != value.rows[index].total { keepDps = false }
                else if value.rows[index].recentDps == nil { value.rows[index].recentDps = row?.recentDps }
                if corrected && row?.healing != value.rows[index].healing { keepHps = false }
                else if value.rows[index].recentHps == nil { value.rows[index].recentHps = row?.recentHps }
            }
            if keepDps && value.recentDps == nil { value.recentDps = latest.recentDps }
            if keepHps && value.recentHps == nil { value.recentHps = latest.recentHps }
        }
        if value.phase == "live" || value.groupState == "ended", let seconds = value.gameSeconds {
            let newcomers = value.rows.filter {
                ($0.total > 0 && damageColors[$0.id] == nil) ||
                (($0.healing ?? 0) > 0 && healingColors[$0.id] == nil)
            }
            for row in newcomers.sorted(by: { $0.id < $1.id }) {
                if row.total > 0 && damageColors[row.id] == nil { damageColors[row.id] = damageColors.count }
                if (row.healing ?? 0) > 0 && healingColors[row.id] == nil { healingColors[row.id] = healingColors.count }
            }
            // A same-time end may keep measured rates already on the chart.
            // Never copy a retained meter rate into a later endpoint.
            let old = points.last?.seconds == seconds ? points.removeLast() : nil
            var rows = observed.rows
            if observed.phase != "live" {
                let prior = Dictionary((old?.rows ?? []).map { ($0.id, $0) }, uniquingKeysWith: { _, last in last })
                for index in rows.indices {
                    let row = prior[rows[index].id]
                    rows[index].recentDps = row?.total == rows[index].total ? row?.recentDps : nil
                    rows[index].recentHps = row?.healing == rows[index].healing ? row?.recentHps : nil
                }
            }
            points.append(OverlayPoint(seconds: seconds, rows: rows,
                recentDps: observed.phase == "live" ? observed.recentDps : (value.recentDps == nil ? nil : old?.recentDps),
                recentHps: observed.phase == "live" ? observed.recentHps : (value.recentHps == nil ? nil : old?.recentHps)))
            points.removeAll { $0.seconds < seconds - 605 }
            if points.count > 1300 { points.removeFirst(points.count - 1300) }
        }
        if value.phase == "live" || value.groupState == "active" {
            endedAt = nil
        } else if ["waitingBattle", "waitingDamage", "ended"].contains(value.phase),
                  !value.rows.isEmpty, endedAt == nil {
            endedAt = now
        }
        latest = value
    }

    func visible(keepSeconds: Double, now: Double) -> Bool {
        guard !latest.rows.isEmpty else { return false }
        return keepSeconds == 0 || endedAt.map { now - $0 < keepSeconds } != false
    }

    func series(metric: String, total: Bool, window: Double) -> (Double, [OverlaySeries]) {
        let end = points.last?.seconds ?? 0
        let start = max(points.first?.seconds ?? 0, end - window)
        let selected = points.filter { $0.seconds >= start }
        if total {
            // Individual windows can differ when one healing counter was unavailable.
            // Plot the same common interval as the dashboard, including unknown rates.
            let samples = selected.map { point -> (Double, Double?) in
                switch metric {
                case "hps": return (point.seconds, point.recentHps)
                case "damage": return (point.seconds, point.rows.isEmpty ? nil : point.rows.reduce(0) { $0 + $1.total })
                default: return (point.seconds, point.recentDps)
                }
            }
            return (start, [OverlaySeries(id: "total", name: "total", slot: 0, points: samples)])
        }
        let healing = metric == "hps"
        let colors = healing ? healingColors : damageColors
        let contributors = latest.rows.filter { (healing ? $0.healing ?? 0 : $0.total) > 0 }
        var series: [OverlaySeries] = []
        var indices: [String: Int] = [:]
        for row in contributors.sorted(by: { $0.id < $1.id }) {
            guard let slot = colors[row.id] else { continue }
            indices[row.id] = series.count
            series.append(OverlaySeries(id: row.id, name: row.name, slot: slot,
                                        points: selected.map { ($0.seconds, nil) }))
        }
        // Visit each row once per sample, leaving gaps for absent operators.
        for (index, point) in selected.enumerated() {
            for row in point.rows {
                guard let line = indices[row.id] else { continue }
                switch metric {
                case "hps": series[line].points[index].1 = row.recentHps
                case "damage": series[line].points[index].1 = row.total
                default: series[line].points[index].1 = row.recentDps
                }
            }
        }
        return (start, series)
    }
}

func overlayLabel(_ key: String, chinese: Bool) -> String {
    let labels: [String: (String, String)] = [
        "meter": ("Damage meter", "伤害统计"), "status": ("Status", "状态行"),
        "curve": ("Chart", "曲线图"), "heads": ("Operator labels", "干员标签"),
        "damage": ("Damage", "伤害"), "dps": ("DPS", "DPS"), "hps": ("HPS", "HPS"),
        "healing": ("Healing", "治疗"), "lastHealing": ("Last healing", "上场治疗"),
        "damageHealing": ("Damage / Healing", "伤害 / 治疗"),
        "dualAxis": ("DPS / HPS", "DPS · HPS 双轴"),
        "leftAxisShort": ("L", "左"), "rightAxisShort": ("R", "右"),
        "copies": ("combined", "合并"),
        "damageShare": ("Dmg %", "伤占比"), "healingShare": ("Heal %", "疗占比"),
        "share": ("Share", "占比"), "total": ("Total", "总计"),
        "unverified": ("Attribution unknown", "归属未验证"),
        "starting": ("Starting…", "正在启动…"), "waitingGame": ("Waiting for the game", "等待游戏"),
        "waitingBattle": ("Waiting for a battle", "等待战斗"), "waitingDamage": ("Waiting for damage", "等待伤害"),
        "syncing": ("Rechecking data", "重新校验数据"), "live": ("Collecting", "正在采集"),
        "paused": ("Paused", "已暂停"), "stalled": ("Game clock paused", "游戏时间已暂停"),
        "delayed": ("Waiting for data", "等待数据"), "ended": ("Battle ended", "战斗已结束"),
        "stopped": ("Stopped", "已停止"), "error": ("Collection error", "采集出错"),
        "preview": ("Example · edit mode", "示例 · 编辑模式"), "previewShort": ("Example", "示例"),
        "seconds": ("s", "秒"),
        "lastBattle": ("Last battle", "上场结果")
    ]
    guard let pair = labels[key] else { return key }
    return chinese ? pair.1 : pair.0
}
