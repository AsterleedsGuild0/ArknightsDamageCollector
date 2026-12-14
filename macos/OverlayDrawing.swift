import AppKit

struct OverlayTextStyle {
    static let defaultColor = overlayColor("#ECEEF0")
    let font: NSFont
    let color: NSColor
    var line: CGFloat { ceil(font.pointSize * 1.5) }

    init(font: NSFont, color: NSColor) {
        self.font = font; self.color = color
    }

    init(_ source: [String: Any], scale: Double, fallbackSize: Double = 13, monospacedDigits: Bool = false) {
        let size = max(1, (overlayNumber(source["size"]) ?? fallbackSize) * scale)
        let bold = source["bold"] as? Bool == true
        let face = (source["font"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let fallback = monospacedDigits
            ? NSFont.monospacedDigitSystemFont(ofSize: size, weight: bold ? .bold : .regular)
            : NSFont.systemFont(ofSize: size, weight: bold ? .bold : .regular)
        if face.isEmpty || face.caseInsensitiveCompare("SF Pro") == .orderedSame {
            font = fallback
        } else if face.caseInsensitiveCompare("SF Mono") == .orderedSame {
            font = NSFont.monospacedSystemFont(ofSize: size, weight: bold ? .bold : .regular)
        } else if let direct = NSFont(name: face, size: size) {
            font = bold ? NSFontManager.shared.convert(direct, toHaveTrait: .boldFontMask) : direct
        } else if let family = NSFontManager.shared.font(withFamily: face,
                                                         traits: bold ? .boldFontMask : [],
                                                         weight: bold ? 9 : 5,
                                                         size: size) {
            font = family
        } else {
            font = fallback
        }
        color = (source["color"] as? String).map(overlayColor) ?? Self.defaultColor
    }

    func width(_ value: String) -> CGFloat {
        ceil((value as NSString).size(withAttributes: [.font: font]).width)
    }

    func fitting(_ text: String, in width: CGFloat) -> OverlayTextStyle {
        let measured = self.width(text)
        guard measured > width, width > 1 else { return self }
        let size = max(1, font.pointSize * (width - 1) / measured)
        return OverlayTextStyle(font: NSFontManager.shared.convert(font, toSize: size), color: color)
    }
}

func overlayColor(_ value: String) -> NSColor {
    let text = value.hasPrefix("#") ? String(value.dropFirst()) : value
    guard (text.count == 6 || text.count == 8), let number = UInt64(text, radix: 16) else {
        return NSColor(calibratedWhite: 0.92, alpha: 1)
    }
    let rgba = text.count == 6 ? (number << 8) | 255 : number
    return NSColor(calibratedRed: Double((rgba >> 24) & 255) / 255,
                   green: Double((rgba >> 16) & 255) / 255,
                   blue: Double((rgba >> 8) & 255) / 255, alpha: Double(rgba & 255) / 255)
}

enum OverlayDraw {
    case fill(NSRect, NSColor, CGFloat = 0)
    case polygon([NSPoint], NSColor)
    case text(String, NSRect, OverlayTextStyle, NSTextAlignment)
    case line([NSPoint], NSColor, CGFloat, Bool = false)
}

struct OverlayPicture {
    var size: NSSize
    var operations: [OverlayDraw] = []
    mutating func text(_ text: String, _ rect: NSRect, _ style: OverlayTextStyle,
                       _ alignment: NSTextAlignment = .left) {
        operations.append(.text(text, rect, style, alignment))
    }
}

private let overlayFormatter: NumberFormatter = {
    let value = NumberFormatter(); value.locale = Locale(identifier: "en_US")
    value.numberStyle = .decimal; value.maximumFractionDigits = 0
    return value
}()

func overlayGrouped(_ value: Double?) -> String {
    guard let value = value, value.isFinite else { return "—" }
    return overlayFormatter.string(from: NSNumber(value: value)) ?? "—"
}

private func overlayRate(_ value: Double?, suffix: Bool) -> String {
    guard let value = value, value.isFinite else { return "—" }
    let formatted = overlayGrouped(value)
    return suffix && formatted != "—" ? formatted + "/s" : formatted
}

private func overlayAxisValue(_ value: Double) -> String {
    guard value.isFinite else { return "—" }
    if value.truncatingRemainder(dividingBy: 1) != 0 {
        return String(format: "%.1f", value)
    }
    return overlayGrouped(value)
}

private func overlayNiceCeiling(_ maximum: Double) -> Double {
    let safe = max(1, maximum)
    let magnitude = pow(10, floor(log10(safe)))
    let factor = [1.0, 1.2, 1.5, 2, 2.5, 3, 4, 5, 6, 8, 10].first { $0 * magnitude >= safe } ?? 10
    return factor * magnitude
}

// Real bridge presentations have a group state. Edit-mode examples do not.
private func attributionNote(_ sample: LivePresentation, chinese: Bool) -> String? {
    sample.groupState == nil || sample.rows.isEmpty ? nil : overlayLabel("unverified", chinese: chinese)
}

private func overlayShare(_ row: LiveRow, useHealing: Bool, totalHealing: Double?) -> String {
    if useHealing {
        guard let healing = row.healing, let total = totalHealing else { return "—" }
        let ratio = total > 0 ? healing / total : 0
        return String(format: "%.1f%%", ratio * 100)
    }
    return String(format: "%.1f%%", row.share * 100)
}

private func overlayCell(_ row: LiveRow, _ field: String, suffix: Bool = true,
                         useHealingShare: Bool = false, totalHealing: Double? = nil) -> String {
    switch field {
    case "damage": return overlayGrouped(row.total)
    case "healing": return overlayGrouped(row.healing)
    case "dps": return overlayRate(row.recentDps, suffix: suffix)
    case "hps": return overlayRate(row.recentHps, suffix: suffix)
    default: return overlayShare(row, useHealing: useHealingShare, totalHealing: totalHealing)
    }
}

private func overlayPhaseColor(_ phase: String) -> NSColor {
    switch phase {
    case "live": return overlayColor("#2EE59D")
    case "error": return overlayColor("#FF6B6B")
    case "paused", "stalled", "delayed": return overlayColor("#FFB74D")
    case "starting", "syncing": return overlayColor("#4FC3F7")
    default: return overlayColor("#90A4AE")
    }
}

func overlayMeter(_ snapshot: LivePresentation, widget: OverlayWidget, chinese: Bool, maxWidth: Double? = nil) -> OverlayPicture {
    let scale = widget.scale, pad = 8 * scale, gap = 12 * scale, inset = 5 * scale
    let title = OverlayTextStyle(widget.object("title"), scale: scale)
    let name = OverlayTextStyle(widget.object("name"), scale: scale)
    let value = OverlayTextStyle(widget.object("value"), scale: scale, monospacedDigits: true)
    let rawFields = widget.fields("columns")
    let showDamage = rawFields.contains("damage") || rawFields.contains("dps")
    let showHps = rawFields.contains("hps")
    let hpsOnly = showHps && !showDamage
    let bothModes = showDamage && showHps
    // In HPS-only mode, prepend total healing so row totals sum to the team header and explain share %.
    let fields = hpsOnly ? ["healing"] + rawFields : rawFields

    var copiesById: [String: Int] = [:]
    if let units = snapshot.board?.units {
        for unit in units { copiesById[unit.key, default: 0] += 1 }
    }
    func displayName(_ row: LiveRow) -> String {
        let count = copiesById[row.id] ?? 0
        return count > 1 ? "\(row.name) ×\(count)" : row.name
    }

    let limit = max(0, Int(widget.number("maxRows")))
    let orderedRows: [LiveRow]
    if hpsOnly {
        let healers = snapshot.rows.filter { ($0.healing ?? 0) > 0 || ($0.recentHps ?? 0) > 0 }
        let source = healers.isEmpty ? snapshot.rows : healers
        orderedRows = source.sorted {
            let left = $0.healing ?? -1, right = $1.healing ?? -1
            if left != right { return left > right }
            let leftRate = $0.recentHps ?? -1, rightRate = $1.recentHps ?? -1
            return leftRate == rightRate ? $0.id < $1.id : leftRate > rightRate
        }
    } else {
        orderedRows = snapshot.rows
    }
    let rows = Array(orderedRows.prefix(limit))

    let teamDamage = snapshot.total ?? (rows.isEmpty ? nil : snapshot.rows.reduce(0) { $0 + $1.total })
    let knownHealing = snapshot.rows.allSatisfy { $0.healing != nil } && !snapshot.rows.isEmpty
    let teamHealing = snapshot.totalHealing ?? (knownHealing ? snapshot.rows.reduce(0) { $0 + ($1.healing ?? 0) } : nil)

    var headerSource = widget.object("value")
    headerSource["size"] = (overlayNumber(headerSource["size"]) ?? 16) * 0.72
    headerSource["bold"] = true
    let baseHeader = OverlayTextStyle(headerSource, scale: scale)
    let header = OverlayTextStyle(font: baseHeader.font, color: value.color.withAlphaComponent(value.color.alphaComponent * 0.62))
    // Shared settings always include a value color. Use the healing accent
    // only while that color is still the default.
    let healingColor = value.color == OverlayTextStyle.defaultColor ? overlayColor("#6EE7B7") : value.color
    let hpsHeader = OverlayTextStyle(font: baseHeader.font, color: healingColor.withAlphaComponent(healingColor.alphaComponent * 0.86))

    let nameWidth = max(80 * scale, min(250 * scale, rows.map { name.width(displayName($0)) }.max() ?? 0))
    let widths = fields.map { field -> CGFloat in
        let template = (field == "damage" || field == "healing") ? "12,345,678" : field == "share" ? "100.0%" : "99,999/s"
        let headerKey = field == "share" && bothModes ? "damageShare" : field
        return max(value.width(template), max(header.width(overlayLabel(headerKey, chinese: chinese)),
                    rows.map { value.width(overlayCell($0, field, useHealingShare: hpsOnly, totalHealing: teamHealing)) }.max() ?? 0))
    }

    let result = snapshot.groupState != "active" && !snapshot.rows.isEmpty &&
        ["waitingBattle", "waitingDamage", "ended"].contains(snapshot.phase)
    let headingKey = hpsOnly
        ? (result ? "lastHealing" : "healing")
        : (result ? "lastBattle" : (bothModes ? "damageHealing" : "damage"))
    let note = attributionNote(snapshot, chinese: chinese)
    let label = overlayLabel(headingKey, chinese: chinese)
    let clock = snapshot.gameSeconds.map { String(format: "%.1f", $0) + overlayLabel("seconds", chinese: chinese) }
    let heading = [note, label, clock].compactMap { $0 }.joined(separator: " · ")
    var headingLines = [heading]
    if let maxWidth, title.width(heading) > maxWidth - 2 * pad {
        // Keep the attribution warning readable without losing the metric or elapsed time.
        let timedLabel = [label, clock].compactMap { $0 }.joined(separator: " · ")
        headingLines = [note].compactMap { $0 }
        if let clock, title.width(timedLabel) > maxWidth - 2 * pad {
            headingLines += [label, clock]
        } else {
            headingLines.append(timedLabel)
        }
    }
    let headingHeight = CGFloat(headingLines.count) * title.line

    let teamSummary: String?
    if hpsOnly {
        teamSummary = teamHealing.map { total in
            let base = overlayGrouped(total)
            if let hps = snapshot.recentHps, hps.isFinite {
                return base + " · " + overlayRate(hps, suffix: true)
            }
            return base
        }
    } else if bothModes {
        teamSummary = teamDamage.map { total in
            var text = overlayGrouped(total)
            if let dps = snapshot.recentDps, dps.isFinite {
                text += " · " + overlayRate(dps, suffix: true)
            }
            if let hps = snapshot.recentHps, hps.isFinite, hps > 0 {
                text += " | HPS " + overlayRate(hps, suffix: true)
            }
            return text
        }
    } else {
        teamSummary = teamDamage.map { total in
            let base = overlayGrouped(total)
            if let dps = snapshot.recentDps, dps.isFinite {
                return base + " · " + overlayRate(dps, suffix: true)
            }
            return base
        }
    }

    var summarySource = widget.object("value")
    summarySource["size"] = (overlayNumber(summarySource["size"]) ?? 16) * 0.82
    summarySource["bold"] = true
    let baseSummary = OverlayTextStyle(summarySource, scale: scale, monospacedDigits: true)
    let summaryColor = hpsOnly ? healingColor : value.color.withAlphaComponent(value.color.alphaComponent * 0.82)
    let summaryStyle = OverlayTextStyle(font: baseSummary.font, color: summaryColor)
    let summaryWidth = teamSummary.map { summaryStyle.width($0) + gap } ?? 0

    // Outside a narrow game margin, stack totals and rates beneath the operator name.
    // Keep text at its normal reading size instead of shrinking an entire wide table.
    let compact = maxWidth != nil
    let totals = fields.filter { $0 != "dps" && $0 != "hps" }
    let rates = fields.filter { $0 == "dps" || $0 == "hps" }
    let dense = compact && rows.count > 7 && !totals.isEmpty
    let compactLines = [dense ? [] : totals, rates].filter { !$0.isEmpty }
    var summaryLines = [String]()
    if let maxWidth, let teamSummary {
        if summaryStyle.width(teamSummary) <= maxWidth - 2 * pad {
            summaryLines = [teamSummary]
        } else {
            summaryLines = [overlayGrouped(hpsOnly ? teamHealing : teamDamage)]
            var teamRates = [String]()
            if !hpsOnly, let dps = snapshot.recentDps, dps.isFinite {
                teamRates.append("DPS " + overlayGrouped(dps))
            }
            if let hps = snapshot.recentHps, hps.isFinite, hpsOnly || (bothModes && hps > 0) {
                teamRates.append("HPS " + overlayGrouped(hps))
            }
            if !teamRates.isEmpty { summaryLines.append(teamRates.joined(separator: "  ")) }
        }
    }
    let nameStyle = dense ? OverlayTextStyle(font: summaryStyle.font, color: name.color) : name
    let rowHeight = compact ? nameStyle.line + CGFloat(compactLines.count) * summaryStyle.line + 4 * scale : max(name.line, value.line)
    let headerHeight = compact ? CGFloat(summaryLines.count) * summaryStyle.line : (rows.isEmpty || fields.isEmpty ? 0 : header.line)
    let dividerGap = rows.isEmpty ? 0 : 4 * scale
    let body = pad + headingHeight + headerHeight + dividerGap
    let width = maxWidth ?? max(2 * pad + inset * 2 + nameWidth + widths.reduce(0, +) + gap * Double(fields.count),
                    title.width(heading) + summaryWidth + 2 * pad)
    var picture = OverlayPicture(size: NSSize(width: width, height: body + rowHeight * Double(rows.count) + pad))

    let damageBarColor = overlayColor(widget.text("barColor"))
    let healingBarColor = overlayColor("#1D6B4A")
    let healingAccentColor = overlayColor("#34D399")
    let track = NSColor.white.withAlphaComponent(0.04)
    let barInset = 2.5 * scale
    let barRadius = 4 * scale
    let mutedName = OverlayTextStyle(font: nameStyle.font, color: name.color.withAlphaComponent(name.color.alphaComponent * 0.52))
    let mutedValue = OverlayTextStyle(font: value.font, color: value.color.withAlphaComponent(value.color.alphaComponent * 0.45))
    let hpsValueStyle = OverlayTextStyle(font: value.font, color: healingColor)

    let peakDamage = rows.map(\.total).max() ?? 0
    let peakHealing = rows.compactMap(\.healing).max() ?? 0
    // In DPS + HPS simultaneous mode, share one physical denominator across damage and healing bars.
    let sharedPeak = max(peakDamage, peakHealing)
    if !rows.isEmpty {
        picture.operations.append(.fill(NSRect(x: pad, y: body - dividerGap / 2, width: width - 2 * pad, height: 1),
                                        NSColor.white.withAlphaComponent(0.12), 0))
    }
    for (index, row) in rows.enumerated() {
        let top = body + Double(index) * rowHeight
        let barHeight = max(2, rowHeight - barInset * 2)
        let trackWidth = width - 2 * pad
        picture.operations.append(.fill(NSRect(x: pad, y: top + barInset, width: trackWidth, height: barHeight), track, barRadius))
        if hpsOnly {
            let ratio = peakHealing > 0 ? min(1, max(0, (row.healing ?? 0) / peakHealing)) : 0
            let barWidth = trackWidth * ratio
            if barWidth > 0 {
                picture.operations.append(.fill(NSRect(x: pad, y: top + barInset, width: barWidth, height: barHeight), healingBarColor, barRadius))
            }
        } else {
            let damageDenominator = bothModes ? sharedPeak : peakDamage
            let dmgRatio = damageDenominator > 0 ? min(1, max(0, row.total / damageDenominator)) : 0
            let barWidth = trackWidth * dmgRatio
            if barWidth > 0 {
                picture.operations.append(.fill(NSRect(x: pad, y: top + barInset, width: barWidth, height: barHeight), damageBarColor, barRadius))
            }
            if bothModes, let healing = row.healing, healing > 0, sharedPeak > 0 {
                let healWidth = trackWidth * min(1, max(0, healing / sharedPeak))
                let accentH = max(2, 3 * scale)
                picture.operations.append(.fill(
                    NSRect(x: pad, y: top + barInset + barHeight - accentH, width: healWidth, height: accentH),
                    healingAccentColor.withAlphaComponent(0.85), accentH / 2))
            }
        }
        let rowActive = hpsOnly ? ((row.healing ?? 0) > 0 || (row.recentHps ?? 0) > 0) : (row.total > 0 || (row.healing ?? 0) > 0)
        let left = pad + inset
        let inner = width - 2 * left
        var availableName = inner
        if dense {
            let numbers = totals.map {
                overlayCell(row, $0, useHealingShare: hpsOnly, totalHealing: teamHealing)
            }.joined(separator: "  ")
            let numberWidth = min(summaryStyle.width(numbers), inner * 0.72)
            availableName = max(0, inner - numberWidth - gap / 2)
            picture.text(numbers, NSRect(x: width - left - numberWidth, y: top, width: numberWidth,
                         height: summaryStyle.line), summaryStyle.fitting(numbers, in: numberWidth), .right)
        }
        picture.text(displayName(row), NSRect(x: left, y: top, width: compact ? availableName : nameWidth,
                     height: compact ? nameStyle.line : rowHeight), rowActive ? nameStyle : mutedName)
        if compact {
            for (line, group) in compactLines.enumerated() {
                let y = top + nameStyle.line + CGFloat(line) * summaryStyle.line
                var right = width - left
                for (index, field) in group.enumerated().reversed() {
                    let cell = overlayCell(row, field, suffix: false, useHealingShare: hpsOnly, totalHealing: teamHealing)
                    let label = field == "share" ? "" : overlayLabel(field, chinese: chinese) + " "
                    let text = label + cell
                    let color = (field == "hps" || field == "healing") ? hpsValueStyle.color : summaryStyle.color
                    let style = OverlayTextStyle(font: summaryStyle.font, color: color)
                    let cellWidth = index == 0 ? max(0, right - left) : min(inner * 0.48, style.width(text))
                    picture.text(text, NSRect(x: index == 0 ? left : right - cellWidth, y: y, width: cellWidth,
                                 height: style.line), style.fitting(text, in: cellWidth), index == 0 ? .left : .right)
                    right -= cellWidth + gap / 2
                }
            }
        }
    }

    if compact {
        let available = width - 2 * pad
        for (index, line) in headingLines.enumerated() {
            let top = pad + CGFloat(index) * title.line
            picture.text(line, NSRect(x: pad, y: top, width: available, height: title.line),
                         title.fitting(line, in: available))
        }
        for (index, line) in summaryLines.enumerated() {
            let top = pad + headingHeight + CGFloat(index) * summaryStyle.line
            picture.text(line, NSRect(x: pad, y: top, width: available, height: summaryStyle.line),
                         summaryStyle.fitting(line, in: available))
        }
        return picture
    }

    picture.text(heading, NSRect(x: pad, y: pad, width: max(0, width - 2 * pad - summaryWidth), height: title.line), title)
    if let teamSummary = teamSummary {
        picture.text(teamSummary, NSRect(x: pad, y: pad, width: width - 2 * pad, height: title.line), summaryStyle, .right)
    }
    if headerHeight > 0 {
        var x = pad + inset + nameWidth
        for (index, field) in fields.enumerated() {
            x += gap
            let isHealField = field == "hps" || field == "healing"
            let headerKey = field == "share" && bothModes ? "damageShare" : field
            picture.text(overlayLabel(headerKey, chinese: chinese), NSRect(x: x, y: pad + title.line,
                             width: widths[index], height: headerHeight),
                         isHealField ? hpsHeader : header, .right)
            for (rowIndex, row) in rows.enumerated() {
                let cellText = overlayCell(row, field, useHealingShare: hpsOnly, totalHealing: teamHealing)
                let muted = cellText == "—" || cellText == "0" || cellText == "0/s" || cellText == "0.0%"
                let cellStyle = muted ? mutedValue : (isHealField ? hpsValueStyle : value)
                picture.text(cellText, NSRect(x: x, y: body + Double(rowIndex) * rowHeight,
                                 width: widths[index], height: rowHeight), cellStyle, .right)
            }
            x += widths[index]
        }
    }
    return picture
}

func overlayStatus(_ text: String, widget: OverlayWidget, phase: String? = nil, maxWidth: Double? = nil) -> OverlayPicture {
    let style = OverlayTextStyle(widget.object("text"), scale: widget.scale)
    let pad = 8 * widget.scale, vertical = 4 * widget.scale
    let dot = phase != nil ? 7 * widget.scale : 0
    let dotGap = phase != nil ? 6 * widget.scale : 0
    let textWidth = maxWidth.map { max(1, $0 - dot - dotGap - 2 * pad) } ?? min(style.width(text), style.font.pointSize * 60)
    var picture = OverlayPicture(size: NSSize(width: textWidth + dot + dotGap + 2 * pad,
                                              height: style.line + 2 * vertical))
    if let phase = phase {
        picture.operations.append(.fill(NSRect(x: pad, y: vertical + (style.line - dot) / 2, width: dot, height: dot),
                                        overlayPhaseColor(phase), dot / 2))
    }
    picture.text(text, NSRect(x: pad + dot + dotGap, y: vertical, width: textWidth, height: style.line), style)
    return picture
}

private struct CurveEntry {
    let label: String
    let latestText: String
    let color: NSColor
    let isRightAxis: Bool
    let dashed: Bool
    let areaFill: Bool
    let points: [(Double, Double?)]
}

func overlayCurve(_ history: OverlayHistory, widget: OverlayWidget, chinese: Bool, maxWidth: Double? = nil) -> OverlayPicture {
    let scale = widget.scale, pad = 8 * scale, gap = 8 * scale
    func chartStyle(_ field: String, limit: Double) -> [String: Any] {
        var style = widget.object(field)
        if let maxWidth, let size = overlayNumber(style["size"]) {
            style["size"] = min(size, maxWidth / (limit * scale))
        }
        return style
    }
    let title = OverlayTextStyle(chartStyle("title", limit: 9), scale: scale)
    let axisSource = chartStyle("axis", limit: 12)
    let axis = OverlayTextStyle(axisSource, scale: scale, monospacedDigits: true)
    let legendName = OverlayTextStyle(axisSource, scale: scale)
    let preferredWidth = max(1, widget.number("width") * scale), plotHeight = max(1, widget.number("height") * scale)
    let window = max(1, widget.number("windowSeconds"))
    var metric = widget.text("metric")
    let totalMode = widget.text("series") == "total"
    let requestedDual = widget.flag("dualAxis")
    let rawPalette = (widget.values["palette"] as? [String]).flatMap { $0.isEmpty ? nil : $0 } ?? ["#49CFF5"]
    let palette = rawPalette.map(overlayColor)
    let dpsAccent = overlayColor("#7AA2FF")
    let hpsAccent = overlayColor("#4ADE80")
    // Lime-green stays visually distinct from default palette slot #50C5B7 (teal).
    let hpsSecond = overlayColor("#A3E635")

    var start = 0.0
    var entries: [CurveEntry] = []
    var dualAxis = false
    var suffix = metric == "damage" ? "" : "/s"

    if requestedDual {
        suffix = "/s"
        let (dpsStart, dpsSeries) = history.series(metric: "dps", total: totalMode, window: window,
                                                   limit: totalMode ? 1 : min(3, palette.count))
        let (hpsStart, hpsSeries) = history.series(metric: "hps", total: totalMode, window: window,
                                                   limit: totalMode ? 1 : 2)
        start = dpsSeries.isEmpty ? hpsStart : (hpsSeries.isEmpty ? dpsStart : min(dpsStart, hpsStart))
        let hasRightValues = hpsSeries.contains { $0.points.contains { $0.1 != nil } }
        let hasLeftValues = dpsSeries.contains { $0.points.contains { $0.1 != nil } }
        dualAxis = hasLeftValues && hasRightValues
        metric = !hasLeftValues && hasRightValues ? "hps" : "dps"

        for (idx, line) in dpsSeries.enumerated() where hasLeftValues || !hasRightValues {
            let color = totalMode ? dpsAccent : palette[idx % palette.count]
            let label = totalMode ? "DPS" : line.name
            entries.append(CurveEntry(
                label: label,
                latestText: overlayRate(line.points.last?.1, suffix: true),
                color: color,
                isRightAxis: false,
                dashed: false,
                areaFill: totalMode,
                points: line.points
            ))
        }
        if hasRightValues {
            let hpsColors = [hpsAccent, hpsSecond]
            for (idx, line) in hpsSeries.enumerated() {
                let color = hpsColors[idx % hpsColors.count]
                let label = totalMode ? "HPS" : line.name
                entries.append(CurveEntry(
                    label: label,
                    latestText: overlayRate(line.points.last?.1, suffix: true),
                    color: color,
                    isRightAxis: dualAxis,
                    dashed: !totalMode && dualAxis,
                    areaFill: totalMode,
                    points: line.points
                ))
            }
        }
    } else {
        let (singleStart, series) = history.series(metric: metric, total: totalMode, window: window, limit: palette.count)
        start = singleStart
        for (idx, line) in series.enumerated() {
            let color = palette[idx % palette.count]
            let label = line.id == "total" ? overlayLabel("total", chinese: chinese) : line.name
            let latest = metric == "damage"
                ? overlayGrouped(line.points.last?.1)
                : overlayRate(line.points.last?.1, suffix: true)
            entries.append(CurveEntry(
                label: label,
                latestText: latest,
                color: color,
                isRightAxis: false,
                dashed: false,
                areaFill: totalMode,
                points: line.points
            ))
        }
    }

    // Fit X-axis to the observed span [start, latest] (capped at `window`) so curves always
    // fill the full plot width and touch both left DPS and right HPS axes with no empty future gap.
    let latestSeconds = entries.flatMap { $0.points.map(\.0) }.max() ?? start
    let observedSpan = latestSeconds - start
    let span = observedSpan > 0 ? min(window, max(1.0, observedSpan)) : window

    // Reserve a visible plot between the axes. Only abbreviate ticks that
    // cannot fit in a narrow column, never the underlying rates.
    let yAxisGap = 6 * scale
    let axisLimit = maxWidth.map { floor(($0 - 2 * pad - 24) / (dualAxis ? 2 : 1) - yAxisGap) } ?? .infinity
    func tick(_ value: Double) -> String {
        let full = overlayAxisValue(value) + suffix
        guard maxWidth != nil && axis.width(full) > axisLimit else { return full }
        for (unit, label) in [(1e9, "G"), (1e6, "M"), (1e3, "k")] where value >= unit {
            return String(format: "%.3g", value / unit) + label
        }
        return overlayAxisValue(value)
    }
    let leftMax = entries.filter { !$0.isRightAxis }.flatMap { $0.points.compactMap(\.1) }.max() ?? 1
    let leftCeiling = overlayNiceCeiling(leftMax)
    let leftTop = tick(leftCeiling)
    let leftMid = tick(leftCeiling / 2)
    let leftZero = tick(0)

    let rightMax = dualAxis ? (entries.filter(\.isRightAxis).flatMap { $0.points.compactMap(\.1) }.max() ?? 1) : 1
    let rightCeiling = overlayNiceCeiling(rightMax)
    let rightTop = tick(rightCeiling)
    let rightMid = tick(rightCeiling / 2)
    let rightZero = leftZero

    var axisTitleSource = axisSource
    axisTitleSource["size"] = max(8, (overlayNumber(axisTitleSource["size"]) ?? 11) * 0.92)
    axisTitleSource["bold"] = true
    let baseAxisTitle = OverlayTextStyle(axisTitleSource, scale: scale)
    let leftAxisTitleStyle = OverlayTextStyle(font: baseAxisTitle.font, color: (metric == "hps" && !dualAxis) ? hpsAccent : dpsAccent)
    let rightAxisTitleStyle = OverlayTextStyle(font: baseAxisTitle.font, color: hpsAccent)

    let leftAxisColor = dualAxis ? dpsAccent.withAlphaComponent(0.92) : axis.color
    let leftAxisStyle = OverlayTextStyle(font: axis.font, color: leftAxisColor)
    let rightAxisStyle = OverlayTextStyle(font: axis.font, color: hpsAccent.withAlphaComponent(0.92))

    let leftAxisWidth = min(axisLimit, max(axis.width(leftTop), axis.width(leftMid), axis.width(leftZero), leftAxisTitleStyle.width("DPS")))
    let rightAxisWidth = dualAxis ? min(axisLimit, max(axis.width(rightTop), axis.width(rightMid), axis.width(rightZero), rightAxisTitleStyle.width("HPS"))) : 0

    let swatchW = max(8 * scale, axis.font.pointSize * 0.9)
    let tagGap = dualAxis ? 4 * scale : 0
    let leftTag = overlayLabel("leftAxisShort", chinese: chinese)
    let rightTag = overlayLabel("rightAxisShort", chinese: chinese)
    let tagWidth = dualAxis ? max(baseAxisTitle.width(leftTag), baseAxisTitle.width(rightTag)) + 8 * scale : 0
    let preferredNameWidth = min(axis.font.pointSize * 8.5, entries.map { legendName.width($0.label) }.max() ?? 0)
    let maxLegendValue = maxWidth.map { max(1, $0 - 2 * pad - swatchW - gap - tagWidth - tagGap - 2 * axis.font.pointSize) } ?? .infinity
    let legendValWidth = min(maxLegendValue, entries.map { axis.width($0.latestText) }.max() ?? 0)
    let fixedLegend = swatchW + gap + tagWidth + tagGap + legendValWidth
    let legendNameWidth = maxWidth.map { max(0, $0 - 2 * pad - fixedLegend) } ?? preferredNameWidth
    let legendWidth = entries.isEmpty || maxWidth != nil ? 0 : gap + fixedLegend + legendNameWidth
    let axes = leftAxisWidth + yAxisGap + (dualAxis ? yAxisGap + rightAxisWidth : 0)
    let plotWidth = maxWidth.map { max(1, $0 - 2 * pad - axes) } ?? preferredWidth

    let titleText = dualAxis ? overlayLabel("dualAxis", chinese: chinese) : overlayLabel(metric, chinese: chinese)
    let durationText = (maxWidth ?? .infinity) < 145 ? "\(Int(window))s" :
        (chinese ? "近 \(Int(window)) 秒" : "\(Int(window)) s window")
    let durationWidth = title.width(durationText)
    let headerMinWidth = pad * 2 + title.width(titleText) + gap + durationWidth

    let note = attributionNote(history.latest, chinese: chinese)
    let noteHeight = note == nil ? 0 : axis.line
    let topTickHalf = axis.line / 2
    let axisTitleY = pad + title.line + noteHeight + 1 * scale
    let axisHeaderHeight = dualAxis ? (baseAxisTitle.line + topTickHalf + 3 * scale) : (topTickHalf + 3 * scale)
    let plotTop = pad + title.line + noteHeight + axisHeaderHeight
    let showTimeAxis = plotWidth >= 140 * scale
    let timeTickOffset = axis.line * 0.55
    let belowPlotHeight = showTimeAxis ? (timeTickOffset + axis.line) : topTickHalf
    let legendHeight = axis.line * Double(entries.count)
    let contentHeight = maxWidth == nil ? max(plotHeight + belowPlotHeight, legendHeight)
        : plotHeight + belowPlotHeight + gap + legendHeight
    let bodyWidth = pad * 2 + leftAxisWidth + yAxisGap + plotWidth + (dualAxis ? yAxisGap + rightAxisWidth : 0) + legendWidth
    let totalWidth = maxWidth ?? max(headerMinWidth, bodyWidth)
    var picture = OverlayPicture(size: NSSize(width: totalWidth, height: plotTop + contentHeight + pad))

    if let note = note {
        let width = max(1, totalWidth - 2 * pad)
        let size = axis.font.pointSize * min(1, width / max(1, axis.width(note)))
        let style = OverlayTextStyle(font: NSFontManager.shared.convert(axis.font, toSize: size), color: axis.color)
        picture.text(note, NSRect(x: pad, y: pad + title.line, width: width, height: noteHeight), style)
    }
    let plot = NSRect(x: pad + leftAxisWidth + yAxisGap, y: plotTop, width: plotWidth, height: plotHeight)
    for step in 0...4 {
        let alpha: CGFloat = step == 4 ? 0.30 : 0.14
        picture.operations.append(.fill(NSRect(x: plot.minX, y: plot.minY + plot.height * Double(step) / 4,
                                              width: plot.width, height: 1), axis.color.withAlphaComponent(alpha)))
    }
    if dualAxis {
        picture.operations.append(.fill(NSRect(x: plot.minX, y: plot.minY, width: 1, height: plot.height), dpsAccent.withAlphaComponent(0.45)))
        picture.operations.append(.fill(NSRect(x: plot.maxX - 1, y: plot.minY, width: 1, height: plot.height), hpsAccent.withAlphaComponent(0.45)))
        picture.text("DPS", NSRect(x: pad, y: axisTitleY, width: leftAxisWidth, height: baseAxisTitle.line), leftAxisTitleStyle, .right)
        picture.text("HPS", NSRect(x: plot.maxX + yAxisGap, y: axisTitleY, width: rightAxisWidth, height: baseAxisTitle.line), rightAxisTitleStyle, .left)
    }

    let legendValStyle = OverlayTextStyle(font: axis.font, color: axis.color.withAlphaComponent(min(1, axis.color.alphaComponent * 1.18)))
    let legendStartX = maxWidth == nil ? plot.maxX + (dualAxis ? yAxisGap + rightAxisWidth : 0) + gap : pad
    let legendTop = maxWidth == nil ? plot.minY : plot.maxY + belowPlotHeight + gap
    for (index, entry) in entries.enumerated() {
        let ceiling = entry.isRightAxis ? rightCeiling : leftCeiling
        var segment: [NSPoint] = []
        func flushSegment() {
            guard segment.count > 1 else { return }
            if entry.areaFill, let first = segment.first, let last = segment.last {
                var area = segment
                area.append(NSPoint(x: last.x, y: plot.maxY))
                area.append(NSPoint(x: first.x, y: plot.maxY))
                picture.operations.append(.polygon(area, entry.color.withAlphaComponent(0.14)))
            }
            picture.operations.append(.line(segment, entry.color, widget.number("lineWidth") * scale, entry.dashed))
        }
        for (seconds, val) in entry.points {
            if let val = val {
                let ratioX = min(1, max(0, (seconds - start) / span))
                segment.append(NSPoint(x: plot.minX + ratioX * plot.width,
                                       y: plot.maxY - min(1, max(0, val / ceiling)) * plot.height))
            } else {
                flushSegment()
                segment.removeAll(keepingCapacity: true)
            }
        }
        flushSegment()

        let top = legendTop + Double(index) * axis.line
        let midY = top + axis.line / 2
        if entry.dashed {
            picture.operations.append(.line([NSPoint(x: legendStartX, y: midY), NSPoint(x: legendStartX + swatchW, y: midY)],
                                            entry.color, max(1.5, 2 * scale), true))
        } else {
            let lineH = max(2, 3 * scale)
            picture.operations.append(.fill(NSRect(x: legendStartX, y: midY - lineH / 2, width: swatchW, height: lineH),
                                            entry.color, lineH / 2))
        }
        var cursorX = legendStartX + swatchW + gap / 2
        if dualAxis {
            let tag = entry.isRightAxis ? rightTag : leftTag
            let tagStyle = entry.isRightAxis ? rightAxisTitleStyle : leftAxisTitleStyle
            let badgeRect = NSRect(x: cursorX, y: top + axis.line * 0.14, width: tagWidth, height: axis.line * 0.72)
            picture.operations.append(.fill(badgeRect, tagStyle.color.withAlphaComponent(0.16), 3 * scale))
            picture.text(tag, NSRect(x: cursorX, y: top, width: tagWidth, height: axis.line), tagStyle, .center)
            cursorX += tagWidth + tagGap
        }
        picture.text(entry.label, NSRect(x: cursorX, y: top, width: legendNameWidth, height: axis.line), legendName)
        picture.text(entry.latestText, NSRect(x: cursorX + legendNameWidth + gap / 2, y: top,
                                              width: legendValWidth, height: axis.line),
                     maxWidth == nil ? legendValStyle : legendValStyle.fitting(entry.latestText, in: legendValWidth), .right)
    }

    let titleWidth = max(0, picture.size.width - 2 * pad - durationWidth - gap)
    picture.text(titleText, NSRect(x: pad, y: pad, width: titleWidth, height: title.line),
                 maxWidth == nil ? title : title.fitting(titleText, in: titleWidth))
    picture.text(durationText, NSRect(x: pad, y: pad, width: picture.size.width - 2 * pad, height: title.line), title, .right)

    // Left Y-axis ticks centered strictly on 100%, 50%, and 0% gridlines.
    picture.text(leftTop, NSRect(x: pad, y: plot.minY - topTickHalf, width: leftAxisWidth, height: axis.line), leftAxisStyle, .right)
    if plot.height >= axis.line * 3 {
        let midStyle = OverlayTextStyle(font: axis.font, color: leftAxisColor.withAlphaComponent(leftAxisColor.alphaComponent * 0.75))
        picture.text(leftMid, NSRect(x: pad, y: plot.minY + plot.height / 2 - topTickHalf,
                                     width: leftAxisWidth, height: axis.line), midStyle, .right)
    }
    if plot.height >= axis.line * 2 {
        let zeroStyle = OverlayTextStyle(font: axis.font, color: leftAxisColor.withAlphaComponent(leftAxisColor.alphaComponent * 0.65))
        picture.text(leftZero, NSRect(x: pad, y: plot.maxY - topTickHalf,
                                      width: leftAxisWidth, height: axis.line), zeroStyle, .right)
    }

    // Right Y-axis ticks (HPS in Dual-Axis mode) centered strictly on 100%, 50%, and 0% gridlines.
    if dualAxis {
        let rightX = plot.maxX + yAxisGap
        picture.text(rightTop, NSRect(x: rightX, y: plot.minY - topTickHalf, width: rightAxisWidth, height: axis.line), rightAxisStyle, .left)
        if plot.height >= axis.line * 3 {
            let midStyle = OverlayTextStyle(font: axis.font, color: hpsAccent.withAlphaComponent(0.72))
            picture.text(rightMid, NSRect(x: rightX, y: plot.minY + plot.height / 2 - topTickHalf,
                                          width: rightAxisWidth, height: axis.line), midStyle, .left)
        }
        if plot.height >= axis.line * 2 {
            let zeroStyle = OverlayTextStyle(font: axis.font, color: hpsAccent.withAlphaComponent(0.62))
            picture.text(rightZero, NSRect(x: rightX, y: plot.maxY - topTickHalf,
                                           width: rightAxisWidth, height: axis.line), zeroStyle, .left)
        }
    }

    if showTimeAxis {
        let timeStyle = OverlayTextStyle(font: axis.font, color: axis.color.withAlphaComponent(axis.color.alphaComponent * 0.62))
        let unit = overlayLabel("seconds", chinese: chinese)
        let startTick = "\(Int(start.rounded()))" + unit
        let endTick = "\(Int((start + span).rounded()))" + unit
        let tickY = plot.maxY + timeTickOffset
        if plotWidth >= 240 * scale {
            let midTick = "\(Int((start + span / 2).rounded()))" + unit
            picture.text(startTick, NSRect(x: plot.minX, y: tickY, width: plot.width / 3, height: axis.line), timeStyle, .left)
            picture.text(midTick, NSRect(x: plot.minX + plot.width / 3, y: tickY, width: plot.width / 3, height: axis.line), timeStyle, .center)
            picture.text(endTick, NSRect(x: plot.minX + plot.width * 2 / 3, y: tickY, width: plot.width / 3, height: axis.line), timeStyle, .right)
        } else {
            picture.text(startTick, NSRect(x: plot.minX, y: tickY, width: plot.width / 2, height: axis.line), timeStyle, .left)
            picture.text(endTick, NSRect(x: plot.minX + plot.width / 2, y: tickY, width: plot.width / 2, height: axis.line), timeStyle, .right)
        }
    }
    return picture
}

func overlayHead(_ row: LiveRow, widget: OverlayWidget, scale: Double, chinese: Bool,
                 totalHealing: Double? = nil, copies: Int = 1) -> OverlayPicture? {
    let rawFields = widget.fields("fields")
    guard !rawFields.isEmpty else { return nil }
    let showDamage = rawFields.contains("damage") || rawFields.contains("dps")
    let showHps = rawFields.contains("hps")
    let hpsOnly = showHps && !showDamage
    let bothModes = showDamage && showHps
    // In HPS-only mode, prepend total healing alongside HPS/share for complete numeric context.
    let fields = hpsOnly ? ["healing"] + rawFields : rawFields

    let healValue = row.healing ?? 0
    let shareUsesHealing = hpsOnly || (bothModes && row.total <= 0 && healValue > 0)

    let baseStyle = OverlayTextStyle(widget.object("text"), scale: scale)
    let labelStyle = OverlayTextStyle(font: baseStyle.font, color: baseStyle.color.withAlphaComponent(baseStyle.color.alphaComponent * 0.78))
    let valueStyle = OverlayTextStyle(widget.object("text"), scale: scale, monospacedDigits: true)
    let hpsValueStyle = OverlayTextStyle(font: valueStyle.font, color: overlayColor("#6EE7B7"))
    let mutedStyle = OverlayTextStyle(font: valueStyle.font, color: valueStyle.color.withAlphaComponent(valueStyle.color.alphaComponent * 0.5))

    let pad = 7 * scale, vertical = 4 * scale, gap = 8 * scale
    let accentH = max(1.5, 2 * scale)
    let names = fields.map { field -> String in
        if field == "share" && bothModes {
            return overlayLabel(shareUsesHealing ? "healingShare" : "damageShare", chinese: chinese)
        }
        return overlayLabel(field, chinese: chinese)
    }
    let values = fields.map { overlayCell(row, $0, suffix: true, useHealingShare: shareUsesHealing, totalHealing: totalHealing) }
    let nameWidth = names.map { labelStyle.width($0) }.max() ?? 0
    let valueWidth = values.map { valueStyle.width($0) }.max() ?? 0

    let copiesText = copies > 1 ? "×\(copies) " + overlayLabel("copies", chinese: chinese) : nil
    var copiesSource = widget.object("text")
    copiesSource["size"] = max(8, (overlayNumber(copiesSource["size"]) ?? 13) * 0.78)
    copiesSource["bold"] = true
    let copiesBase = OverlayTextStyle(copiesSource, scale: scale)
    let copiesStyle = OverlayTextStyle(font: copiesBase.font, color: overlayColor("#FCD34D"))
    let copiesHeight = copiesText != nil ? copiesStyle.line : 0
    let contentWidth = max(nameWidth + gap + valueWidth, copiesText.map { copiesStyle.width($0) } ?? 0)

    var picture = OverlayPicture(size: NSSize(width: pad * 2 + contentWidth,
                                              height: accentH + vertical * 2 + copiesHeight + valueStyle.line * Double(fields.count)))
    let dmgColor = overlayColor("#60A5FA").withAlphaComponent(0.9)
    let healColor = overlayColor("#4ADE80").withAlphaComponent(0.9)
    if hpsOnly || (bothModes && row.total <= 0 && healValue > 0) {
        picture.operations.append(.fill(NSRect(x: 0, y: 0, width: picture.size.width, height: accentH), healColor, 0))
    } else if bothModes && row.total > 0 && healValue > 0 {
        let ratio = min(0.8, max(0.2, row.total / (row.total + healValue)))
        let dmgW = picture.size.width * ratio
        picture.operations.append(.fill(NSRect(x: 0, y: 0, width: dmgW, height: accentH), dmgColor, 0))
        picture.operations.append(.fill(NSRect(x: dmgW, y: 0, width: picture.size.width - dmgW, height: accentH), healColor, 0))
    } else {
        picture.operations.append(.fill(NSRect(x: 0, y: 0, width: picture.size.width, height: accentH), dmgColor, 0))
    }

    if let copiesText = copiesText {
        picture.text(copiesText, NSRect(x: pad, y: accentH + vertical, width: contentWidth, height: copiesHeight), copiesStyle, .center)
    }
    let rowsTop = accentH + vertical + copiesHeight
    for index in fields.indices {
        let top = rowsTop + Double(index) * valueStyle.line
        let cellText = values[index]
        let muted = cellText == "—" || cellText == "0" || cellText == "0/s" || cellText == "0.0%"
        let isHealField = fields[index] == "hps" || fields[index] == "healing" || (fields[index] == "share" && shareUsesHealing)
        let style = muted ? mutedStyle : (isHealField ? hpsValueStyle : valueStyle)
        picture.text(names[index], NSRect(x: pad, y: top, width: nameWidth, height: valueStyle.line), labelStyle)
        picture.text(cellText, NSRect(x: pad + contentWidth - valueWidth, y: top, width: valueWidth, height: valueStyle.line),
                     style, .right)
    }
    return picture
}

final class OverlayCanvas: NSView {
    var picture = OverlayPicture(size: .zero)
    var background = NSColor.clear
    var editTitle: String?
    var pressed: ((NSPoint) -> Void)?
    var dragged: ((NSPoint, Bool) -> Void)?
    var scrolled: ((Double) -> Void)?
    override var isFlipped: Bool { true }
    override var acceptsFirstResponder: Bool { false }
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }

    private func screenPoint(_ event: NSEvent) -> NSPoint {
        event.window?.convertPoint(toScreen: event.locationInWindow) ?? NSEvent.mouseLocation
    }
    override func mouseDown(with event: NSEvent) { pressed?(screenPoint(event)) }
    override func mouseDragged(with event: NSEvent) { dragged?(screenPoint(event), false) }
    override func mouseUp(with event: NSEvent) { dragged?(screenPoint(event), true) }
    override func scrollWheel(with event: NSEvent) {
        let delta = event.hasPreciseScrollingDeltas ? event.scrollingDeltaY / 20 : event.scrollingDeltaY
        if delta != 0 { scrolled?(max(-5, min(5, Double(delta)))) }
    }

    override func draw(_ dirtyRect: NSRect) {
        let radius: CGFloat = 6
        let container = NSBezierPath(roundedRect: bounds, xRadius: radius, yRadius: radius)
        NSGraphicsContext.saveGraphicsState()
        container.addClip()
        background.setFill(); bounds.fill()
        let header: CGFloat = editTitle == nil ? 0 : 22
        NSGraphicsContext.saveGraphicsState()
        NSAffineTransform.translate(y: header)
        for operation in picture.operations {
            switch operation {
            case let .fill(rect, color, corner):
                color.setFill()
                if corner > 0 {
                    let clamped = min(corner, min(rect.width, rect.height) / 2)
                    NSBezierPath(roundedRect: rect, xRadius: clamped, yRadius: clamped).fill()
                } else {
                    rect.fill()
                }
            case let .polygon(points, color):
                guard let first = points.first, points.count >= 3 else { continue }
                let path = NSBezierPath(); path.move(to: first)
                points.dropFirst().forEach { path.line(to: $0) }
                path.close()
                color.setFill(); path.fill()
            case let .line(points, color, width, dashed):
                guard let first = points.first else { continue }
                let path = NSBezierPath(); path.move(to: first)
                points.dropFirst().forEach { path.line(to: $0) }
                path.lineWidth = max(0.5, width)
                path.lineCapStyle = .round; path.lineJoinStyle = .round
                if dashed {
                    let pattern: [CGFloat] = [5, 3.5]
                    path.setLineDash(pattern, count: 2, phase: 0)
                }
                color.setStroke(); path.stroke()
            case let .text(text, rect, style, alignment):
                let paragraph = NSMutableParagraphStyle()
                paragraph.alignment = alignment; paragraph.lineBreakMode = .byTruncatingTail
                let textHeight = style.font.ascender - style.font.descender
                let target = NSRect(x: rect.minX, y: rect.minY + max(0, (rect.height - textHeight) / 2),
                                    width: max(0, rect.width), height: textHeight + 2)
                (text as NSString).draw(with: target, options: [.usesLineFragmentOrigin, .truncatesLastVisibleLine],
                    attributes: [.font: style.font, .foregroundColor: style.color, .paragraphStyle: paragraph])
            }
        }
        NSGraphicsContext.restoreGraphicsState()
        if let title = editTitle {
            NSColor(calibratedRed: 0.05, green: 0.3, blue: 0.2, alpha: 0.95).setFill()
            NSRect(x: 0, y: 0, width: bounds.width, height: 22).fill()
            let paragraph = NSMutableParagraphStyle()
            paragraph.lineBreakMode = .byTruncatingTail
            (title as NSString).draw(with: NSRect(x: 8, y: 3, width: max(0, bounds.width - 16), height: 18),
                options: [.usesLineFragmentOrigin, .truncatesLastVisibleLine],
                attributes: [.font: NSFont.systemFont(ofSize: 12, weight: .semibold),
                             .foregroundColor: NSColor.white, .paragraphStyle: paragraph])
        }
        NSGraphicsContext.restoreGraphicsState()
        if bounds.width > 1 && bounds.height > 1 && (editTitle != nil || background.alphaComponent > 0.01) {
            let borderRect = bounds.insetBy(dx: 0.5, dy: 0.5)
            let border = NSBezierPath(roundedRect: borderRect, xRadius: max(0, radius - 0.5), yRadius: max(0, radius - 0.5))
            border.lineWidth = 1
            (editTitle != nil ? NSColor.systemGreen : NSColor.white.withAlphaComponent(0.12)).setStroke()
            border.stroke()
        }
    }
}

private extension NSAffineTransform {
    static func translate(y: CGFloat) {
        let transform = NSAffineTransform(); transform.translateX(by: 0, yBy: y); transform.concat()
    }
}
