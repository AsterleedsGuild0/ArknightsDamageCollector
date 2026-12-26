import AppKit

func checkCurveStyles(_ config: OverlayConfiguration, expect: (Bool, String) throws -> Void) throws {
    func configure(_ fields: [String: Any]) -> OverlayWidget {
        config.replace(["widgets": ["curve": fields]])
        return config.widget("curve")
    }
    let old: [String: Any] = ["metric": "hps", "lineWidth": 19, "smooth": false, "palette": ["#123456", "bad"]]
    var healing = configure(old).object("hps")
    try expect(overlayNumber(healing["lineWidth"]) == 6 && healing["smooth"] as? Bool == false && healing["dashed"] as? Bool == true &&
               (healing["palette"] as? [String])?.prefix(2).elementsEqual(["#123456", "#A3E635"]) == true,
               "Legacy single HPS keeps its style and valid colors, normalizing against healing defaults")
    healing = configure(old.merging(["dualAxis": true]) { _, new in new }).object("hps")
    try expect(overlayNumber(healing["lineWidth"]) == 6 && healing["smooth"] as? Bool == false &&
               (healing["palette"] as? [String])?.first == "#4ADE80",
               "Legacy dual curves share width and smoothing but keep separate palettes")
    healing = configure(old.merging(["hps": ["dashed": false]]) { _, new in new }).object("hps")
    try expect(overlayNumber(healing["lineWidth"]) == 2 && healing["smooth"] as? Bool == true && healing["dashed"] as? Bool == false,
               "An explicitly supplied HPS style does not inherit missing fields from DPS")

    let times = [1.0, 2, 4, 5, 6, 8, 9]
    let rates: [Double?] = [10, 40, 20, nil, 0, 100, 30]
    func history(damage: Bool, healing: Bool) -> OverlayHistory {
        let history = OverlayHistory()
        for (time, rate) in zip(times, rates) {
            var sample = LivePresentation(phase: "live", gameSeconds: time, round: 1)
            sample.recentDps = damage ? rate : nil
            sample.recentHps = healing ? rate.map { $0 * 10 } : nil
            sample.rows = [LiveRow(id: "char_test", name: "Test", total: damage ? time * 100 : 0,
                                   averageDps: nil, recentDps: sample.recentDps, healing: healing ? time * 10 : 0,
                                   averageHps: nil, recentHps: sample.recentHps,
                                   physical: 0, arts: 0, trueDamage: 0, elemental: 0, share: 1)]
            history.observe(sample, now: time)
        }
        return history
    }
    let board = history(damage: true, healing: true)
    let red = overlayColor("#CC1100"), green = overlayColor("#00CC11")
    var style: [String: Any] = ["dualAxis": true, "scale": 1.5, "series": "total", "palette": ["#CC1100"],
                                "lineWidth": 6, "dashed": true, "smooth": true,
                                "hps": ["palette": ["#00CC11"], "lineWidth": 1, "dashed": false, "smooth": false]]
    typealias Trace = (path: NSBezierPath, color: NSColor, stroke: CurveStroke, plot: NSRect?, area: Bool)
    func traces(_ chart: OverlayPicture) -> [Trace] {
        chart.operations.compactMap { op -> Trace? in
            guard case let .line(path, color, stroke, plot, area) = op else { return nil }
            return (path, color, stroke, plot, area)
        }
    }
    func isOnSide(_ rect: NSRect, _ plot: NSRect, right: Bool) -> Bool {
        right ? rect.minX >= plot.maxX : rect.maxX <= plot.minX
    }
    for swapped in [false, true] {
        style["swapAxes"] = swapped
        let widget = configure(style)
        let chart = overlayCurve(board, widget: widget, chinese: false)
        let curves = traces(chart)
        for (color, right, ceiling) in [(red, swapped, 100.0), (green, !swapped, 1000.0)] {
            let smooth = color == red
            let metric = curves.filter { $0.color == color }
            let lines = metric.filter { $0.plot != nil }, legend = metric.filter { $0.plot == nil }
            try expect(lines.count == 2 && legend.count == 1 && lines.allSatisfy(\.area),
                       "Each metric paints a separate total area and stroke on each side of a missing sample")
            guard let plot = lines.first?.plot, let swatch = legend.first else { continue }
            try expect(isOnSide(swatch.path.bounds, plot, right: right), "The legend follows its own physical axis")
            try expect(chart.operations.contains { op in
                if case let .text(text, rect, _, _) = op {
                    return text == overlayGrouped(ceiling) + "/s" && isOnSide(rect, plot, right: right) && rect.midY == plot.minY
                }
                return false
            }, "The selected side carries that metric's own scale and top tick")
            try expect(metric.allSatisfy { $0.stroke.width == (smooth ? 9 : 1.5) && $0.stroke.dashed == smooth },
                       "The total strokes and their legend samples share the metric-specific width and dashing")
            swatch.stroke.apply(to: swatch.path)
            var count = 0, phase: CGFloat = 0
            swatch.path.getLineDash(nil, count: &count, phase: &phase)
            var dash = [CGFloat](repeating: 0, count: count)
            if count > 0 { swatch.path.getLineDash(&dash, count: &count, phase: &phase) }
            try expect(dash == (smooth ? [7.5, 5.25] : []), "AppKit receives the scaled dash lengths or an actual solid stroke")

            for (line, firstIndex) in zip(lines, [0, 4]) {
                try expect(line.path.elementCount == 3, "Curves keep exactly the three measured knots in each uninterrupted span")
                guard line.path.elementCount == 3 else { continue }
                var previous = NSPoint.zero
                for i in 0..<3 {
                    var points = [NSPoint](repeating: .zero, count: 3)
                    let kind = line.path.element(at: i, associatedPoints: &points)
                    let end = points[i > 0 && smooth ? 2 : 0], index = firstIndex + i
                    let x = plot.minX + plot.width * (times[index] - 1) / 8
                    let y = plot.maxY - plot.height * rates[index]! / 100
                    try expect(kind == (i == 0 ? .moveTo : (smooth ? .curveTo : .lineTo)) &&
                               abs(end.x - x) < 0.001 && abs(end.y - y) < 0.001,
                               "Both interpolation modes pass through the measured value at the original time")
                    if i > 0 && smooth {
                        let range = min(previous.y, end.y)...max(previous.y, end.y)
                        try expect(range.contains(points[0].y) && range.contains(points[1].y) &&
                                   previous.x <= points[0].x && points[0].x <= points[1].x && points[1].x <= end.x,
                                   "Irregular samples and reversals remain bounded by the adjacent measurements")
                    }
                    previous = end
                }
            }
        }
        for compact in [overlayCurve(board, widget: widget, chinese: false, availableWidth: 380),
                        overlayCurve(board, widget: widget, chinese: false, maxWidth: 130)] {
            let curves = traces(compact)
            guard let plot = curves.compactMap(\.plot).first else { try expect(false, "A compact chart retains its plot"); continue }
            let swatches = curves.filter { $0.plot == nil }
            try expect(swatches.count == 2 && swatches.allSatisfy {
                $0.path.currentPoint.y > plot.maxY && (($0.path.bounds.midX > compact.size.width / 2) == (($0.color == green) != swapped))
            }, "Narrow screen and external dock legends both reflow below on the chosen sides")
        }
        for dual in [false, true] {
            for healingOnly in [false, true] {
                var single = style
                single["dualAxis"] = dual
                single["metric"] = healingOnly ? "hps" : "dps"
                let chart = overlayCurve(history(damage: !healingOnly, healing: healingOnly), widget: configure(single), chinese: false)
                let curves = traces(chart), color = healingOnly ? green : red, right = healingOnly != swapped
                let ticks = chart.operations.compactMap { op -> NSRect? in
                    if case let .text(text, rect, _, _) = op, text == "0/s" { return rect }; return nil
                }
                guard let plot = curves.compactMap(\.plot).first, let swatch = curves.first(where: { $0.plot == nil }) else {
                    try expect(false, "A single active metric has a visible stroke and legend"); continue
                }
                try expect(curves.allSatisfy { $0.color == color } && ticks.count == 1 && isOnSide(ticks[0], plot, right: right) &&
                           isOnSide(swatch.path.bounds, plot, right: right),
                           "Explicit and fallback single axes retain the metric's style, physical ticks and legend")
            }
        }
    }
    var healingStyle = style
    healingStyle["smooth"] = false
    healingStyle["hps"] = ["smooth": true, "dashed": true, "lineWidth": 5, "palette": ["#00CC11"]]
    let healingOnly = traces(overlayCurve(history(damage: false, healing: true), widget: configure(healingStyle), chinese: false))
    let healingPaths = healingOnly.filter { $0.plot != nil }
    try expect(healingPaths.count == 2 && healingPaths.allSatisfy {
        $0.path.elementCount == 3 && $0.path.element(at: 1) == .curveTo &&
        $0.stroke.dashed && $0.stroke.width == 7.5 && $0.color == green
    }, "HPS-only fallback honors HPS smoothing even when DPS is straight")
    style["metric"] = "damage"; style["dualAxis"] = false
    let damage = traces(overlayCurve(board, widget: configure(style), chinese: false))
    try expect(damage.contains { $0.plot != nil } && damage.allSatisfy { $0.color == red && $0.stroke.dashed && $0.stroke.width == 9 },
               "Cumulative damage follows DPS styling even with a separate HPS style")
}
