import AppKit
import Foundation

do {
    NSApplication.shared.setActivationPolicy(.accessory)
    var checks = 0
    func expect(_ value: Bool, _ message: String) throws { checks += 1; try checked(value, message) }
    let badDefaults = Data(#"{"defaults":{"widgets":{"meter":{},"status":{},"curve":{}}},"ranges":{}}"#.utf8)
    for invalid in [badDefaults, Data("broken".utf8)] {
        do {
            _ = try OverlayConfiguration(data: invalid)
            try expect(false, "Invalid defaults must be rejected")
        } catch LiveDiagnostic.invalidDefaults {
            try expect(LiveDiagnostic.invalidDefaults.message(chinese: true) != LiveDiagnostic.invalidDefaults.message(chinese: false),
                       "Invalid shared defaults have a bilingual diagnostic")
        }
    }
    let config = try OverlayConfiguration(data: Data(contentsOf: URL(fileURLWithPath: CommandLine.arguments[1])))
    try expect(config.widget("meter").enabled && !config.widget("curve").enabled, "Shared defaults are consumed without a second schema")
    config.replace(["widgets": ["meter": ["scale": 99, "opacity": -3, "maxRows": 2, "background": "invalid"],
                                "curve": ["enabled": true, "metric": "hps", "palette": ["#123456"]]]])
    try expect(config.widget("meter").scale == 4 && config.widget("meter").number("opacity") == 0.1,
               "Invalid numeric settings stay inside shared limits")
    try expect(config.widget("meter").text("background") == "#101418C8" && config.widget("status").enabled,
               "Partial objects preserve each widget's defaults")
    try expect((config.widget("curve").values["palette"] as? [String])?.count == 8, "Partial palettes preserve every color slot")
    config.replace(["widgets": ["meter": ["enabled": 1, "scale": true]]])
    try expect(config.widget("meter").enabled && config.widget("meter").scale == 1, "Booleans cannot masquerade as numeric settings")
    let moved = config.move("meter", x: -5, y: 2, scale: 0.1)
    try expect(moved == ["x": 0, "y": 1, "scale": 0.25] && config.widget("status").number("x") == 0.01,
               "Editing changes only the chosen widget and clamps its layout")
    try expect(config.move("heads", x: 0.5).isEmpty, "World-position labels cannot acquire a screen anchor")
    config.replace([:])

    config.move("meter", x: 0.7, y: 0.4, scale: 1.5)
    let appearance = OverlayUpdate(data: Data(#"{"revision":4,"config":{"widgets":{"meter":{"maxRows":5}}}}"#.utf8))!
    config.update(appearance)
    try expect(config.revision == 4 && config.widget("meter").number("x") == 0.7 &&
               config.widget("meter").number("y") == 0.4 && config.widget("meter").scale == 1.5 &&
               config.widget("meter").number("maxRows") == 5,
               "A delayed appearance save preserves the position and scale changed by a gesture")
    let reset = OverlayUpdate(data: Data(#"{"revision":5,"config":{"widgets":{"meter":{"scale":2}}}}"#.utf8))!
    let explicitScale = config.update(reset)
    try expect(config.widget("meter").scale == 2 && config.widget("meter").number("x") == 0.7 &&
               explicitScale["meter"] == ["scale": 2],
               "An explicit scale edit replaces scale without restoring a stale position and reports only explicit axes")
    try expect(OverlayUpdate(data: Data(#"{"revision":-1,"config":{}}"#.utf8)) == nil &&
               OverlayUpdate(data: Data(#"{"revision":true,"config":{}}"#.utf8)) == nil &&
               OverlayUpdate(data: Data(#"{"revision":1,"config":[]}"#.utf8)) == nil,
               "Invalid revision and configuration envelopes are rejected")
    let mixedWidgets = OverlayUpdate(data: Data(#"{"revision":6,"config":{"widgets":{"meter":{"x":null,"maxRows":7},"extra":null}}}"#.utf8))!
    config.update(mixedWidgets)
    try expect(config.widget("meter").number("x") == 0.7 && config.widget("meter").number("maxRows") == 7,
               "Non-dictionary sibling widgets and null coordinates preserve existing placement")
    config.replace(["widgets": ["meter": ["background": "#123456\n"]]])
    try expect(config.widget("meter").text("background") == "#101418C8",
               "Colors with trailing newlines are rejected")
    config.replace([:])

    var layouts = PendingOverlayLayouts()
    layouts.append(4, "meter", ["x": 0.7])
    layouts.append(5, "meter", ["scale": 2.2])
    let oldMove = layouts.take()!
    try expect(oldMove.revision == 4 && oldMove.layout == ["meter": ["x": 0.7]],
               "Pending old positions keep their original revision so the GUI can reject stale fields")
    let newScale = layouts.take()!
    try expect(newScale.revision == 5 && newScale.layout == ["meter": ["scale": 2.2]] && layouts.take() == nil,
               "Scaling reports only scale and cannot undo a newer form position")
    layouts.append(4, "meter", ["x": 0.1])
    layouts.append(5, "meter", ["x": 0.8])
    let latestMove = layouts.take()!
    try expect(latestMove.revision == 5 && latestMove.layout == ["meter": ["x": 0.8]] && layouts.take() == nil,
               "Repeated coordinates coalesce to the latest gesture without growing a queue")
    let encoded = try JSONSerialization.jsonObject(with: JSONEncoder().encode(newScale)) as! [String: Any]
    try expect((encoded["revision"] as? NSNumber)?.uint64Value == 5 &&
               (encoded["layout"] as? [String: [String: Double]]) == ["meter": ["scale": 2.2]],
               "The Swift layout wire envelope matches the upstream revision and layout contract")
    layouts.append(6, "heads", ["x": 0.2]); layouts.append(6, "meter", ["color": 1, "x": .nan])
    try expect(layouts.take() == nil, "Only finite placed coordinates enter the bounded output queue")
    layouts.append(7, "meter", ["dock": 2, "dockY": 0.25])
    layouts.append(8, "meter", ["dockY": 0.75])
    layouts.append(8, "heads", ["dock": 1])
    let pendingSide = layouts.take(), pendingHeight = layouts.take()
    try expect(pendingSide?.revision == 7 && pendingSide?.layout == ["meter": ["dock": 2]] &&
               pendingHeight?.revision == 8 && pendingHeight?.layout == ["meter": ["dockY": 0.75]],
               "Dock changes and outside heights retain their independent form revisions")

    func row(_ id: String, damage: Double, healing: Double?, rate: Double?) -> LiveRow {
        LiveRow(id: id, name: id, total: damage, averageDps: damage, recentDps: rate,
                healing: healing, averageHps: healing, recentHps: rate.map { $0 / 2 },
                physical: damage, arts: 0, trueDamage: 0, elemental: 0, share: 0.5)
    }
    let history = OverlayHistory()
    let narrowHistory = OverlayHistory()
    var big = LivePresentation(phase: "live", gameSeconds: 1, round: 1)
    big.rows = [row("char_test", damage: 2_000_000, healing: 1_000_000, rate: 1_000_000)]
    narrowHistory.observe(big, now: 1)
    big.gameSeconds = 2
    narrowHistory.observe(big, now: 2)
    var narrowValues = config.widget("curve").values
    narrowValues["dualAxis"] = true
    narrowValues["scale"] = 0.68
    let narrowChart = overlayCurve(narrowHistory, widget: OverlayWidget(id: "curve", values: narrowValues),
                                   chinese: true, maxWidth: 96)
    try expect(narrowChart.operations.allSatisfy { op in
        if case let .text(_, rect, _, _) = op { return rect.minX >= 0 && rect.maxX <= narrowChart.size.width }
        return true
    }, "High DPS and HPS ticks stay inside narrow chart margins")
    var snapshot = LivePresentation(phase: "live", gameSeconds: 1, round: 1)
    snapshot.rows = [row("char_guard", damage: 200, healing: 0, rate: 10), row("char_medic", damage: 10, healing: 100, rate: 20)]
    snapshot.recentDps = 30; snapshot.recentHps = 15
    history.observe(snapshot, now: 1)
    snapshot.gameSeconds = 2; history.observe(snapshot, now: 2)
    let (_, healing) = history.series(metric: "hps", total: false, window: 60)
    try expect(healing.count == 1 && healing[0].id == "char_medic", "Healing curves omit operators who have never healed")
    let (start, damage) = history.series(metric: "damage", total: false, window: 60)
    try expect(start == 1 && damage.map(\.id) == ["char_guard", "char_medic"],
               "Curves start at the first observation and include all contributors")
    let (_, total) = history.series(metric: "hps", total: true, window: 60)
    try expect(total[0].points.last?.1 == 15, "Total HPS follows the measured team rate")
    snapshot.gameSeconds = 3; snapshot.rows[0] = row("char_guard", damage: 250, healing: 0, rate: nil)
    snapshot.recentDps = nil; snapshot.recentHps = nil
    history.observe(snapshot, now: 3)
    try expect(history.series(metric: "dps", total: true, window: 60).1[0].points.last?.1 == nil,
               "Unknown rates break a curve instead of becoming zero")
    history.observe(snapshot, now: 4)
    try expect(history.points.count == 3, "Repeated presentation updates do not duplicate chart samples")
    snapshot.phase = "ended"; history.observe(snapshot, now: 5)
    try expect(history.visible(keepSeconds: 3, now: 7) && !history.visible(keepSeconds: 3, now: 8), "Retention expires using elapsed wall time")
    try expect(history.visible(keepSeconds: 0, now: 1000), "Zero retention keeps the previous round")
    snapshot.round = 2; snapshot.gameSeconds = 0.5; snapshot.phase = "live"
    history.observe(snapshot, now: 9)
    try expect(history.points.count == 1 && history.points[0].seconds == 0.5, "A new round cannot join the previous curve")

    let sameEnd = OverlayHistory()
    var point = LivePresentation(phase: "live", round: 1, groupState: "active")
    for time in [1.0, 2, 3] {
        point.gameSeconds = time; point.total = time * 100; point.totalHealing = time * 50
        point.recentDps = time == 1 ? nil : 100; point.recentHps = time == 1 ? nil : 50
        point.rows = [row("char_guard", damage: time * 100, healing: time * 50, rate: point.recentDps)]
        sameEnd.observe(point, now: time)
    }
    point.phase = "ended"; point.groupState = "ended"; point.recentDps = nil; point.recentHps = nil
    point.rows = [row("char_guard", damage: 300, healing: 150, rate: nil)]
    sameEnd.observe(point, now: 4); sameEnd.observe(point, now: 5)
    try expect(sameEnd.points.map(\.recentDps) == [nil, 100, 100] &&
               sameEnd.points.last?.rows.first?.recentHps == 50, "An unchanged end keeps the two measured chart points")
    point.totalHealing = 155
    point.rows = [row("char_guard", damage: 300, healing: 155, rate: nil)]
    sameEnd.observe(point, now: 6)
    try expect(sameEnd.points.last?.recentDps == 100 && sameEnd.points.last?.recentHps == nil &&
               sameEnd.points.last?.rows.first?.recentDps == 100 && sameEnd.points.last?.rows.first?.recentHps == nil,
               "A healing correction only invalidates the affected series")

    let corrected = OverlayHistory()
    var revised = LivePresentation(phase: "live", gameSeconds: 2, round: 1, groupState: "active",
                                   total: 600, recentDps: 500, totalHealing: 300, recentHps: 250)
    revised.rows = [row("char_guard", damage: 600, healing: 300, rate: 500)]
    corrected.observe(revised, now: 2)
    revised.phase = "ended"; revised.groupState = "ended"
    revised.total = 150; revised.totalHealing = 75; revised.recentDps = nil; revised.recentHps = nil
    revised.rows = [row("char_guard", damage: 150, healing: 75, rate: nil)]
    corrected.observe(revised, now: 3)
    corrected.observe(revised, now: 4)
    try expect(corrected.latest.recentDps == nil && corrected.latest.recentHps == nil &&
               corrected.latest.rows.first?.recentDps == nil && corrected.latest.rows.first?.recentHps == nil,
               "A same-clock correction invalidates rolling rates based on superseded totals")

    for chinese in [false, true] {
        for example in [false, true] {
            let widgets = OverlayHistory()
            for time in [1.0, 2.0] {
                var value = LivePresentation(phase: "live", gameSeconds: time, round: 1)
                value.groupState = example ? nil : "active"
                value.rows = [row("char_guard", damage: time * 100, healing: 20, rate: 100)]
                widgets.observe(value, now: time)
            }
            let warning = chinese ? "归属未验证" : "Attribution unknown"
            for picture in [overlayMeter(widgets.latest, widget: config.widget("meter"), chinese: chinese),
                            overlayCurve(widgets, widget: config.widget("curve"), chinese: chinese)] {
                let labelled = picture.operations.contains { op in
                    if case let .text(value, _, _, _) = op { return value.contains(warning) }
                    return false
                }
                try expect(labelled != example, "Each real numeric widget discloses unknown attribution, excluding examples")
            }
        }
    }

    let defaults = try OverlayConfiguration(data: Data(contentsOf: URL(fileURLWithPath: CommandLine.arguments[1])))
    for chinese in [false, true] {
        for ended in [false, true] {
            var sample = LivePresentation(phase: ended ? "ended" : "live", gameSeconds: 123.4,
                                          round: 1, groupState: ended ? "ended" : "active")
            sample.rows = [row("char_guard", damage: 600, healing: 150, rate: 125)]
            var values = defaults.widget("meter").values
            values["scale"] = 171.0 / 200
            let picture = overlayMeter(sample, widget: OverlayWidget(id: "meter", values: values),
                                       chinese: chinese, maxWidth: 171)
            let note = chinese ? "归属未验证" : "Attribution unknown"
            let title = overlayLabel(ended ? "lastBattle" : "damage", chinese: chinese)
            var headings: [CGRect] = []
            for op in picture.operations {
                guard case let .text(text, rect, style, _) = op,
                      text.contains(note) || text.contains(title) || text.contains("123.4") else { continue }
                try expect(style.font.pointSize >= 11 && style.width(text) <= rect.width &&
                           !headings.contains(where: { $0.intersects(rect) }),
                           "Readable narrow meter heading: \(text), \(style.font.pointSize) pt")
                headings.append(rect)
            }
            try expect(headings.count >= 2, "The attribution warning and timed heading have their own space")
        }
    }

    let retained = OverlayHistory()
    var result = LivePresentation(phase: "live", gameSeconds: 10, round: 1)
    result.rows = [row("char_guard", damage: 500, healing: 0, rate: 100),
                   row("char_medic", damage: 0, healing: 300, rate: 40)]
    retained.observe(result, now: 10)
    result.phase = "waitingBattle"
    result.rows = [row("char_guard", damage: 500, healing: 0, rate: nil),
                   row("char_medic", damage: 0, healing: 300, rate: nil)]
    retained.observe(result, now: 11)
    retained.observe(result, now: 12)
    try expect(retained.latest.rows[0].recentDps == 100 && retained.latest.rows[1].recentHps == 20,
               "Repeated preparation updates preserve the last battle's observed DPS and HPS")
    let retainedText = overlayMeter(retained.latest, widget: config.widget("meter"), chinese: true).operations.compactMap { op -> String? in
        if case let .text(value, _, _, _) = op { return value }; return nil
    }
    try expect(retainedText.contains(where: { $0.contains("上场结果") }) && retainedText.contains("100/s"),
               "Retained rates are labelled as the previous battle rather than live collection")
    try expect(retained.points.count == 1, "Retention does not append fictitious chart observations")
    result.phase = "delayed"; retained.observe(result, now: 13)
    try expect(retained.latest.rows[0].recentDps == nil && retained.latest.rows[1].recentHps == nil,
               "A delayed stream cannot keep showing stale rates as current")
    result.phase = "ended"; retained.observe(result, now: 14)
    try expect(retained.latest.rows[1].recentHps == nil, "Settlement does not invent rates missing before the transition")
    result.phase = "live"; result.round = 2; result.gameSeconds = 1
    retained.observe(result, now: 15)
    try expect(retained.latest.rows[0].recentDps == nil && retained.latest.rows[1].recentHps == nil,
               "No previous battle rates survive a new round")

    let baseline = DamageHistory()
    for (seconds, amount) in [(0.0, 1.0), (0.5, 101.0)] {
        _ = baseline.observe(Sample(status: "live", battle_token: "short", frame: Int(seconds * 30),
            game_seconds: seconds, ended: 0, operators: ["char_guard": Damage(physical: amount, arts: 0, true_damage: 0, elemental: 0, healing: amount)], observed_epoch: seconds + 100))
    }
    try expect(baseline.recentDPS(for: "char_guard") == nil && baseline.recentHPS() == nil,
               "Like Windows, recent DPS and HPS require at least one observed game second")
    _ = baseline.observe(Sample(status: "live", battle_token: "short", frame: 30,
        game_seconds: 1, ended: 0, operators: ["char_guard": Damage(physical: 201, arts: 0, true_damage: 0, elemental: 0, healing: 201)], observed_epoch: 101))
    try expect(baseline.recentDPS(for: "char_guard") == 200 && baseline.recentHPS() == 200,
               "Rates become available when the observed span reaches one second")

    // One operator has a gap while the other keeps healing. Their independent
    // baselines differ, so summing their per-operator rates is not a team rate.
    let mixedRates = DamageHistory()
    for (i, heals) in [(100.0, 100.0), (nil, 150.0), (150.0, 300.0), (200.0, 300.0)].enumerated() {
        mixedRates.observe(Sample(status: "live", battle_token: "mixed", frame: i * 30,
            game_seconds: Double(i), ended: 0, operators: [
                "char_a": Damage(physical: 0, arts: 0, true_damage: 0, elemental: 0, healing: heals.0),
                "char_b": Damage(physical: 0, arts: 0, true_damage: 0, elemental: 0, healing: heals.1)
            ], observed_epoch: Double(i)))
    }
    let mixedHistory = OverlayHistory()
    let liveNames = LiveNames(tableURL: nil, language: "en")
    let mixedValue = livePresentation(history: mixedRates, phase: "live", detail: nil,
                                      revision: 1, observedAt: nil, names: liveNames)
    mixedHistory.observe(mixedValue, now: 4)
    try expect(mixedValue.recentHps == 50 &&
               mixedHistory.series(metric: "hps", total: true, window: 60).1[0].points.last?.1 == 50,
               "Chart and dashboard must use the same measured team HPS interval")

    let gameHistory = DamageHistory()
    for (seconds, damage) in [(0.0, 1.0), (2.0, 101.0), (4.0, 401.0), (5.5, 551.0)] {
        _ = gameHistory.observe(Sample(status: "live", battle_token: "fixture", frame: Int(seconds * 30),
            game_seconds: seconds, ended: 0, operators: ["char_guard": Damage(physical: damage, arts: 0, true_damage: 0, elemental: 0, healing: damage)], observed_epoch: seconds + 100))
    }
    try expect(gameHistory.recentDPS(for: "char_guard") == 100 && gameHistory.recentHPS(for: "char_guard") == 100,
               "The recent window includes the nearest sample at or before five seconds")

    let priorSegment = gameHistory.rateSegment
    gameHistory.observe(Sample(status: "live", battle_token: "fixture", frame: 270,
        game_seconds: 9, ended: 0, operators: ["char_guard": Damage(physical: 901, arts: 0, true_damage: 0, elemental: 0, healing: 901)], observed_epoch: 109))
    try expect(gameHistory.rateSegment != priorSegment && gameHistory.recentDPS() == nil && gameHistory.recentHPS() == nil,
               "More than three game seconds breaks both rate baselines")
    let interruption = OverlayHistory()
    var partial = LivePresentation(phase: "live", gameSeconds: 1, round: 1, rateSegment: 0)
    partial.rows = [row("char_guard", damage: 50, healing: 10, rate: 50)]
    interruption.observe(partial, now: 1)
    partial.phase = "waitingDamage"; partial.groupState = "active"; partial.rateSegment = 1
    partial.rows[0].recentDps = nil; partial.rows[0].recentHps = nil
    interruption.observe(partial, now: 2)
    let activeText = overlayMeter(interruption.latest, widget: config.widget("meter"), chinese: false).operations.compactMap { op -> String? in
        if case let .text(value, _, _, _) = op { return value }; return nil
    }
    try expect(!activeText.contains(where: { $0.contains("Last battle") }), "Missing current counters must not label a previous battle")
    try expect(interruption.points.isEmpty && interruption.latest.rows[0].recentDps == nil,
               "A missing table cannot resurrect the previous rate")
    try expect(interruption.visible(keepSeconds: 1, now: 8),
               "An active battle waiting for counters does not start the previous-result timer")
    partial.phase = "live"; partial.gameSeconds = 4
    partial.rows = [row("char_guard", damage: 80, healing: 20, rate: 25)]
    interruption.observe(partial, now: 4)
    partial.phase = "ended"; partial.groupState = "carriedForward"
    partial.rows[0].recentDps = nil; partial.rows[0].recentHps = nil
    interruption.observe(partial, now: 5)
    try expect(interruption.latest.rows[0].recentHps == nil && interruption.points.count == 1,
               "A carried settlement adds no observation and does not borrow a rate")

    let placement = OverlayPlacement(level: "Activities/ACT3AUTOCHESS/level_act3autochess_m01", width: 55, height: 36,
                                    units: [OverlayUnit(key: "char_guard", col: 4, row: 31, height: 0, verifiedLocal: true)])
    let spot = OverlayCamera(placement: placement, size: CGSize(width: 5120, height: 2160))!.spot(placement.units[0])
    try expect(abs(spot.point.x - 2398.5) < 4 && abs(spot.point.y - 1032) < 5, "Camera matches the upstream measured battle position")
    try expect(OverlayCamera(placement: placement, size: CGSize(width: 1920, height: 1200)) == nil,
               "An uncalibrated narrow viewport does not display misleading labels")
    let mixed = OverlayPlacement(level: placement.level, width: 55, height: 36, units: placement.units + [OverlayUnit(key: "char_medic", col: 5, row: 16, height: 0, verifiedLocal: true)])
    try expect(OverlayCamera(placement: mixed, size: CGSize(width: 1920, height: 1080)) == nil,
               "Mixed camera regions do not place labels")
    let invalid = OverlayPlacement(level: placement.level, width: 55, height: 36, units: [OverlayUnit(key: "char_x", col: 999, row: 31, height: 0, verifiedLocal: true)])
    try expect(!invalid.valid, "Out-of-map tiles are rejected")
    let picture = overlayMeter(snapshot, widget: config.widget("meter"), chinese: true)
    try expect(picture.size.width > 0 && picture.size.height > 0 && picture.size.width < 2000,
               "Native font measurement produces bounded, nonempty widgets")
    let text = picture.operations.compactMap { op -> String? in if case let .text(value, _, _, _) = op { return value }; return nil }
    try expect(text.contains("char_guard") && text.contains("DPS") && text.contains("260"),
               "The meter draws the current operators, selected columns, and team total summary")
    let emptyMeterText = overlayMeter(LivePresentation(phase: "waitingBattle"), widget: config.widget("meter"), chinese: true).operations.compactMap { op -> String? in
        if case let .text(value, _, _, _) = op { return value }; return nil
    }
    try expect(emptyMeterText.count == 1 && !emptyMeterText.contains("DPS"),
               "An empty meter draws only its title without floating column headers")
    var emptyPaletteValues = config.widget("curve").values
    emptyPaletteValues["palette"] = [] as [String]
    let emptyPaletteCurve = overlayCurve(history, widget: OverlayWidget(id: "curve", values: emptyPaletteValues), chinese: false)
    try expect(emptyPaletteCurve.size.width > 0 && emptyPaletteCurve.size.height > 0,
               "An empty curve palette falls back safely without dividing by zero")
    let lowRateHistory = OverlayHistory()
    var lowSnap = LivePresentation(phase: "live", gameSeconds: 1, round: 1)
    lowSnap.rows = [row("char_guard", damage: 4.5, healing: 0, rate: 4.5)]
    lowSnap.recentDps = 4.5
    lowRateHistory.observe(lowSnap, now: 1)
    lowSnap.gameSeconds = 2; lowRateHistory.observe(lowSnap, now: 2)
    let lowCurveText = overlayCurve(lowRateHistory, widget: config.widget("curve"), chinese: false).operations.compactMap { op -> String? in
        if case let .text(value, _, _, _) = op { return value }; return nil
    }
    try expect(lowCurveText.contains("5/s") && lowCurveText.contains("2.5/s") && lowCurveText.contains("0/s"),
               "Curve Y-axis labels include top, half-integer midpoint, and zero baseline")
    config.replace(["widgets": ["curve": ["dualAxis": true]]])
    try expect(config.widget("curve").flag("dualAxis"), "Dual-axis curve flag is accepted from shared defaults")
    config.replace(["widgets": ["curve": ["dualAxis": "yes"]]])
    try expect(!config.widget("curve").flag("dualAxis"), "Non-boolean dual-axis curve setting falls back to false")
    config.replace([:])

    let dualHistory = OverlayHistory()
    var dualSnap = LivePresentation(phase: "live", gameSeconds: 1, round: 1)
    dualSnap.total = 2100; dualSnap.recentDps = 2000; dualSnap.totalHealing = 600; dualSnap.recentHps = 500
    dualSnap.rows = [row("char_guard", damage: 2000, healing: 0, rate: 2000),
                     row("char_medic", damage: 100, healing: 600, rate: 1000)]
    dualSnap.board = OverlayPlacement(level: placement.level, width: 55, height: 36, units: [
        OverlayUnit(key: "char_guard", col: 4, row: 31, height: 0, verifiedLocal: true),
        OverlayUnit(key: "char_guard", col: 6, row: 31, height: 0, verifiedLocal: true),
        OverlayUnit(key: "char_medic", col: 5, row: 30, height: 1, verifiedLocal: true),
    ])
    dualHistory.observe(dualSnap, now: 1)
    dualSnap.gameSeconds = 2; dualHistory.observe(dualSnap, now: 2)
    for metric in ["dps", "hps", "damage"] {
        config.replace(["widgets": ["curve": ["metric": metric, "series": "total", "palette": ["#FF0000"]]]])
        let picture = overlayCurve(dualHistory, widget: config.widget("curve"), chinese: false)
        let colors = picture.operations.compactMap { op -> NSColor? in
            if case let .line(_, color, _, _, _) = op { return color }
            return nil
        }
        try expect(colors == [overlayColor("#FF0000"), overlayColor("#FF0000")],
                   "Single-axis total \(metric) and its legend use the first configured palette slot")
    }
    config.replace([:])
    var dualCurveValues = config.widget("curve").values
    dualCurveValues["dualAxis"] = true
    dualCurveValues["series"] = "operators"
    let dualCurvePic = overlayCurve(dualHistory, widget: OverlayWidget(id: "curve", values: dualCurveValues), chinese: true)
    let dualCurveText = dualCurvePic.operations.compactMap { op -> String? in if case let .text(value, _, _, _) = op { return value }; return nil }
    let hasDashedHps = dualCurvePic.operations.contains {
        if case let .line(_, color, stroke, plot, _) = $0 { return plot != nil && color == overlayColor("#4ADE80") && stroke.dashed }
        return false
    }
    try expect(dualCurveText.contains("DPS") && dualCurveText.contains("HPS") && hasDashedHps,
               "Dual-axis operator curve draws independent DPS/HPS axes and default dashed HPS lines")

    let roster = OverlayHistory()
    var wave = LivePresentation(phase: "live", gameSeconds: 1, round: 1)
    wave.rows = (0..<10).map { row("char_\($0)", damage: Double(20 - $0), healing: $0 < 4 ? 10 : 0, rate: 10) }
    roster.observe(wave, now: 1)
    func legend(_ board: OverlayHistory) -> [(String, NSColor, CGFloat, Bool)] {
        let chart = overlayCurve(board, widget: OverlayWidget(id: "curve", values: dualCurveValues), chinese: false)
        var swatch: NSColor?
        var items: [(String, NSColor, CGFloat, Bool)] = []
        for op in chart.operations {
            switch op {
            case let .line(_, color, _, nil, _): swatch = color
            case let .text(label, _, style, align) where label.hasPrefix("char_"):
                if let swatch { items.append((label, swatch, style.font.pointSize, align == .right)) }
            default: break
            }
        }
        return items
    }
    wave.gameSeconds = 2
    roster.observe(wave, now: 2)
    let initial = legend(roster)
    try expect(initial.count == 14 && Set(initial.map { $0.1 }).count == 14 &&
               initial.allSatisfy { $0.2 < 11 }, "A long legend shrinks and extends both palettes without dropping lines")
    wave.rows = wave.rows.reversed().enumerated().map { index, item in
        row(item.id, damage: Double(50 - index), healing: item.healing == 0 ? 0 : Double(50 - index), rate: 15)
    }
    wave.rows.append(row("char_new", damage: 1, healing: 0, rate: 1))
    wave.gameSeconds = 3
    roster.observe(wave, now: 3)
    wave.gameSeconds = 4
    roster.observe(wave, now: 4)
    let reordered = legend(roster)
    for side in [false, true] {
        let before = initial.filter { $0.3 == side }, after = reordered.filter { $0.3 == side }
        try expect(after.map(\.0) == before.map(\.0) + (side ? [] : ["char_new"]) &&
                   zip(before, after).allSatisfy { $0.0.1 == $0.1.1 },
                   "Changing rank preserves ID order and colors within each legend group")
    }
    wave.round = 2
    wave.rows = [row("char_new", damage: 1, healing: 0, rate: 1)]
    roster.observe(wave, now: 5)
    try expect(roster.series(metric: "damage", total: false, window: 60).1.map(\.id) == ["char_new"],
               "A new round hides absent contributors")
    wave.gameSeconds = 5
    roster.observe(wave, now: 6)
    try expect(legend(roster).first?.1 == reordered.first { $0.0 == "char_new" }?.1,
               "A solo operator keeps its expanded palette color")
    wave.round = 3
    wave.rows = [row("char_1", damage: 30, healing: 10, rate: 4), row("char_00", damage: 1, healing: 0, rate: 1)]
    roster.observe(wave, now: 7)
    wave.gameSeconds = 6
    roster.observe(wave, now: 8)
    let returned = legend(roster)
    try expect(returned.map { $0.0 } == ["char_00", "char_1", "char_1"] &&
               returned[1].1 == initial.first { $0.0 == "char_1" && !$0.3 }?.1 &&
               returned[2].1 == initial.first { $0.0 == "char_1" && $0.3 }?.1,
               "An earlier ID sorts first without taking a returning operator's damage or healing color")

    let onlyHealing = OverlayHistory()
    var fixture = dualSnap
    fixture.rows = [row("char_medic", damage: 0, healing: 600, rate: 1000)]
    onlyHealing.observe(fixture, now: 1)
    let healingPicture = overlayCurve(onlyHealing, widget: OverlayWidget(id: "curve", values: dualCurveValues), chinese: false)
    let healingLabels = healingPicture.operations.compactMap { op -> String? in
        if case let .text(value, _, _, _) = op { return value }; return nil
    }
    try expect(healingLabels.contains("HPS") && !healingLabels.contains("DPS"), "A single healing axis uses the HPS title")
    fixture.phase = "ended"; fixture.groupState = "ended"; fixture.gameSeconds = 3
    fixture.rows = [row("char_medic", damage: 100, healing: 600, rate: nil)]
    onlyHealing.observe(fixture, now: 2)
    fixture.rows = [row("char_medic", damage: 95, healing: 600, rate: nil)]
    onlyHealing.observe(fixture, now: 3)
    try expect(onlyHealing.points.count == 2 && onlyHealing.series(metric: "damage", total: true, window: 60).1[0].points.last?.1 == 95,
               "A confirmed same-time correction replaces the cumulative endpoint")
    try expect(onlyHealing.series(metric: "hps", total: true, window: 60).1[0].points.last?.1 == nil,
               "Meter retention cannot fabricate a rolling settlement rate")
    for (configured, expected) in [(nil, "#6EE7B7"), ("#000000", "#000000"), ("#10203080", "#10203080")] {
        for mixed in [true, false] {
            var meter: [String: Any] = ["background": "#6EE7B7", "columns": ["damage": mixed, "dps": mixed, "hps": true]]
            if let configured { meter["value"] = ["color": configured] }
            config.replace(["widgets": ["meter": meter]])
            let pic = overlayMeter(dualSnap, widget: config.widget("meter"), chinese: false)
            let labels = pic.operations.compactMap { op -> (String, NSColor)? in
                if case let .text(text, _, style, _) = op { return (text, style.color) }
                return nil
            }
            let color = overlayColor(expected)
            try expect(labels.contains { $0.0 == "500/s" && $0.1 == color }, "Healing cells respect the chosen value color")
            if !mixed {
                try expect(labels.contains { $0.0 == "600" && $0.1 == color } &&
                           labels.contains { $0.0 == "600 · 500/s" && $0.1 == color },
                           "Healing totals and summary use the same value color as HPS")
            }
        }
    }
    config.replace([:])
    var hpsOnlyMeterValues = config.widget("meter").values
    hpsOnlyMeterValues["columns"] = ["damage": false, "dps": false, "hps": true, "share": true]
    let hpsOnlyMeterText = overlayMeter(dualSnap, widget: OverlayWidget(id: "meter", values: hpsOnlyMeterValues), chinese: true).operations.compactMap { op -> String? in
        if case let .text(value, _, _, _) = op { return value }; return nil
    }
    try expect(hpsOnlyMeterText.contains(where: { $0.contains("治疗") }) && hpsOnlyMeterText.contains("char_medic") && !hpsOnlyMeterText.contains("char_guard") && hpsOnlyMeterText.contains("100.0%"),
               "HPS-only meter ranks active healers, uses healing title, and computes healing share")

    let multiCopyMeterText = overlayMeter(dualSnap, widget: config.widget("meter"), chinese: true).operations.compactMap { op -> String? in
        if case let .text(value, _, _, _) = op { return value }; return nil
    }
    try expect(multiCopyMeterText.contains("char_guard ×2"),
               "Meter labels operators with multiple deployed copies on the board")
    try expect(hpsOnlyMeterText.contains("600"),
               "HPS-only meter includes per-operator total healing so rows reconcile with team total and share")

    // Regression: combined DPS+HPS meter bars share one physical denominator max(peakDamage, peakHealing).
    var bothMeterValues = config.widget("meter").values
    bothMeterValues["columns"] = ["damage": true, "dps": true, "hps": true, "share": true]
    let bothMeterPic = overlayMeter(dualSnap, widget: OverlayWidget(id: "meter", values: bothMeterValues), chinese: true)
    let rowBarWidths = bothMeterPic.operations.compactMap { op -> (CGFloat, CGFloat)? in
        if case let .fill(rect, _, corner) = op, corner > 0, rect.height >= 2 {
            return (rect.width, rect.height)
        }
        return nil
    }
    let maxBarWidth = rowBarWidths.map(\.0).max() ?? 1
    let healAccentWidths = rowBarWidths.filter { $0.1 <= 3.5 }.map(\.0)
    try expect(healAccentWidths.count == 1 && abs((healAccentWidths[0] / maxBarWidth) - (600.0 / 2000.0)) < 0.02,
               "Combined DPS+HPS meter scales healing sub-bars against shared peak max(damage, healing)")

    // Regression: curve X-axis stretches observed span [start, latest] edge-to-edge with no empty future gap,
    // and narrow curve widths expand to keep title and window badge from overlapping.
    let shortHistory = OverlayHistory()
    var shortSnap = LivePresentation(phase: "live", gameSeconds: 1, round: 1)
    shortSnap.rows = [row("char_guard", damage: 1000, healing: 0, rate: 500),
                      row("char_medic", damage: 50, healing: 400, rate: 200)]
    shortSnap.recentDps = 700; shortSnap.recentHps = 350
    shortHistory.observe(shortSnap, now: 1)
    shortSnap.gameSeconds = 20; shortHistory.observe(shortSnap, now: 20)
    var shortCurveValues = config.widget("curve").values
    shortCurveValues["dualAxis"] = true
    shortCurveValues["width"] = 240.0
    shortCurveValues["windowSeconds"] = 60.0
    let shortCurvePic = overlayCurve(shortHistory, widget: OverlayWidget(id: "curve", values: shortCurveValues), chinese: true)
    let shortCurveTexts = shortCurvePic.operations.compactMap { op -> (String, NSRect)? in
        if case let .text(value, rect, _, _) = op { return (value, rect) }; return nil
    }
    let gridRight = shortCurvePic.operations.compactMap { op -> CGFloat? in
        if case let .fill(rect, _, 0) = op, rect.height == 1, rect.width > 100 { return rect.maxX }; return nil
    }.first ?? 0
    let maxLineX = shortCurvePic.operations.compactMap { op -> CGFloat? in
        if case let .line(path, _, _, .some, _) = op { return path.currentPoint.x }; return nil
    }.filter { $0 <= gridRight + 0.5 }.max() ?? 0
    try expect(abs(maxLineX - gridRight) < 1.0,
               "Curve spans full plot width to right axis without leaving an empty future-time void")
    try expect(!shortCurveTexts.contains(where: { $0.0 == "61秒" }) && shortCurveTexts.contains(where: { $0.0 == "20秒" }),
               "Curve X-axis end tick reflects the latest observed second rather than an empty future bound")

    var narrowCurveValues = shortCurveValues
    narrowCurveValues["width"] = 120.0
    let narrowCurvePic = overlayCurve(shortHistory, widget: OverlayWidget(id: "curve", values: narrowCurveValues), chinese: true)
    let narrowCurveTexts = narrowCurvePic.operations.compactMap { op -> (String, NSRect)? in
        if case let .text(value, rect, _, _) = op { return (value, rect) }; return nil
    }
    if let titleBox = narrowCurveTexts.first(where: { $0.0.contains("双轴") })?.1,
       let windowBox = narrowCurveTexts.first(where: { $0.0.contains("近 60 秒") })?.1 {
        let titleStyle = OverlayTextStyle(config.widget("curve").object("title"), scale: 1)
        try expect(titleBox.width >= titleStyle.width("DPS · HPS 双轴") - 0.5 && windowBox.maxX <= narrowCurvePic.size.width,
                   "Narrow curve widens enough to prevent title and duration header overlap")
    }

    var hpsOnlyHeadValues = config.widget("heads").values
    hpsOnlyHeadValues["fields"] = ["damage": false, "dps": false, "hps": true, "share": true]
    let hpsOnlyHeadText = overlayHead(dualSnap.rows[1], widget: OverlayWidget(id: "heads", values: hpsOnlyHeadValues), scale: 1.0, chinese: true, totalHealing: 600, copies: 2)!.operations.compactMap { op -> String? in
        if case let .text(value, _, _, _) = op { return value }; return nil
    }
    try expect(hpsOnlyHeadText.contains("×2 合并") && hpsOnlyHeadText.contains("600") && hpsOnlyHeadText.contains("500/s") && hpsOnlyHeadText.contains("100.0%"),
               "Head cards display multi-copy badges, total healing, /s rates, and healing share in HPS-only mode")

    var bothHeadValues = config.widget("heads").values
    bothHeadValues["fields"] = ["damage": true, "dps": true, "hps": true, "share": true]
    let hybridHead = overlayHead(dualSnap.rows[1], widget: OverlayWidget(id: "heads", values: bothHeadValues), scale: 1.0, chinese: true, totalHealing: 600)!
    let hybridAccentBars = hybridHead.operations.filter { if case let .fill(rect, _, 0) = $0 { return rect.minY == 0 }; return false }
    let hybridHeadText = hybridHead.operations.compactMap { op -> String? in if case let .text(value, _, _, _) = op { return value }; return nil }
    try expect(hybridAccentBars.count == 2 && hybridHeadText.contains("伤占比") && hybridHeadText.contains("1,000/s") && hybridHeadText.contains("500/s"),
               "Hybrid head cards render split damage/healing top accent bars, explicit share label, and /s rate units")

    let pingFang = OverlayTextStyle(["font": "PingFang SC", "size": 14.0, "bold": false], scale: 1)
    let sfMono = OverlayTextStyle(["font": "SF Mono", "size": 14.0, "bold": true], scale: 1)
    try expect(pingFang.font.pointSize == 14 && sfMono.font.pointSize == 14,
               "macOS family font names resolve cleanly without crashing")
    let statusPic = overlayStatus("Collecting", widget: config.widget("status"), phase: "live")
    let statusDots = statusPic.operations.filter { if case .fill = $0 { return true }; return false }
    try expect(statusDots.count == 1, "Status pill draws a semantic phase dot when a phase is provided")
    let headPic = overlayHead(lowSnap.rows[0], widget: config.widget("heads"), scale: 1.0, chinese: false)!
    let headRightAligned = headPic.operations.contains { if case let .text(_, _, _, align) = $0 { return align == .right }; return false }
    try expect(headRightAligned, "Operator head labels right-align numeric values")
    var medicOnlySnap = LivePresentation(phase: "live", gameSeconds: 5, round: 1)
    medicOnlySnap.rows = [row("char_medic", damage: 0, healing: 500, rate: 80)]
    var hpsMeterValues = config.widget("meter").values
    hpsMeterValues["columns"] = ["damage": true, "hps": true]
    let hpsMeterPic = overlayMeter(medicOnlySnap, widget: OverlayWidget(id: "meter", values: hpsMeterValues), chinese: false)
    let medicHpsAlpha = hpsMeterPic.operations.compactMap { op -> CGFloat? in
        if case let .text(val, _, style, _) = op, val == "40/s" { return style.color.alphaComponent }
        return nil
    }.first
    try expect(medicHpsAlpha != nil && medicHpsAlpha! > 0.8,
               "Zero-damage healing operators keep non-zero HPS cells at full brightness")
    var nonFiniteSnap = LivePresentation(phase: "live", gameSeconds: 1, round: 1)
    nonFiniteSnap.rows = [row("char_guard", damage: 100, healing: 0, rate: .nan)]
    let nonFiniteMeterText = overlayMeter(nonFiniteSnap, widget: config.widget("meter"), chinese: false).operations.compactMap { op -> String? in
        if case let .text(value, _, _, _) = op { return value }; return nil
    }
    try expect(nonFiniteMeterText.contains("—") && !nonFiniteMeterText.contains("—/s"),
               "Non-finite rates render as unavailable without a trailing unit suffix")
    try checkCurveStyles(config, expect: expect)
    try checkDocking(resources: URL(fileURLWithPath: CommandLine.arguments[1]).deletingLastPathComponent(), expect: expect)
    print("Native overlay: \(checks) assertions passed; synthetic fixtures only")
} catch { fputs("\(error)\n", stderr); exit(1) }
