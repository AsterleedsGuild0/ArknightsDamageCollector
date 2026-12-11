import AppKit

struct OverlayTextStyle {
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
        let base = (!face.isEmpty ? NSFont(name: face, size: size) : nil) ?? fallback
        font = bold ? NSFontManager.shared.convert(base, toHaveTrait: .boldFontMask) : base
        color = overlayColor(source["color"] as? String ?? "#ECEEF0")
    }

    func width(_ value: String) -> CGFloat {
        ceil((value as NSString).size(withAttributes: [.font: font]).width)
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
    case text(String, NSRect, OverlayTextStyle, NSTextAlignment)
    case line([NSPoint], NSColor, CGFloat)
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

private func overlayCell(_ row: LiveRow, _ field: String, suffix: Bool = true) -> String {
    switch field {
    case "damage": return overlayGrouped(row.total)
    case "dps": return overlayRate(row.recentDps, suffix: suffix)
    case "hps": return overlayRate(row.recentHps, suffix: suffix)
    default: return String(format: "%.1f%%", row.share * 100)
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

func overlayMeter(_ snapshot: LivePresentation, widget: OverlayWidget, chinese: Bool) -> OverlayPicture {
    let scale = widget.scale, pad = 8 * scale, gap = 12 * scale, inset = 5 * scale
    let title = OverlayTextStyle(widget.object("title"), scale: scale)
    let name = OverlayTextStyle(widget.object("name"), scale: scale)
    let value = OverlayTextStyle(widget.object("value"), scale: scale, monospacedDigits: true)
    var headerSource = widget.object("value")
    headerSource["size"] = (overlayNumber(headerSource["size"]) ?? 16) * 0.72
    headerSource["bold"] = true
    let baseHeader = OverlayTextStyle(headerSource, scale: scale)
    let header = OverlayTextStyle(font: baseHeader.font, color: value.color.withAlphaComponent(value.color.alphaComponent * 0.62))
    let rows = Array(snapshot.rows.prefix(max(0, Int(widget.number("maxRows")))))
    let fields = widget.fields("columns")
    let nameWidth = max(80 * scale, min(240 * scale, rows.map { name.width($0.name) }.max() ?? 0))
    let widths = fields.map { field -> CGFloat in
        let template = field == "damage" ? "12,345,678" : field == "share" ? "100.0%" : "99,999/s"
        return max(value.width(template), max(header.width(overlayLabel(field, chinese: chinese)),
                    rows.map { value.width(overlayCell($0, field)) }.max() ?? 0))
    }
    let result = ["waitingBattle", "waitingDamage", "ended"].contains(snapshot.phase) && !snapshot.rows.isEmpty
    let heading = overlayLabel(result ? "lastBattle" : "damage", chinese: chinese) + (snapshot.gameSeconds.map { String(format: " · %.1f", $0) + overlayLabel("seconds", chinese: chinese) } ?? "")
    let teamTotal = snapshot.total ?? (rows.isEmpty ? nil : snapshot.rows.reduce(0) { $0 + $1.total })
    let teamSummary: String? = teamTotal.map { total in
        let base = overlayGrouped(total)
        if let dps = snapshot.recentDps, dps.isFinite {
            return base + " · " + overlayRate(dps, suffix: true)
        }
        return base
    }
    var summarySource = widget.object("value")
    summarySource["size"] = (overlayNumber(summarySource["size"]) ?? 16) * 0.82
    summarySource["bold"] = true
    let baseSummary = OverlayTextStyle(summarySource, scale: scale, monospacedDigits: true)
    let summaryStyle = OverlayTextStyle(font: baseSummary.font, color: value.color.withAlphaComponent(value.color.alphaComponent * 0.8))
    let summaryWidth = teamSummary.map { summaryStyle.width($0) + gap } ?? 0
    let rowHeight = max(name.line, value.line)
    let headerHeight = rows.isEmpty || fields.isEmpty ? 0 : header.line
    let dividerGap = rows.isEmpty ? 0 : 4 * scale
    let body = pad + title.line + headerHeight + dividerGap
    let width = max(2 * pad + inset * 2 + nameWidth + widths.reduce(0, +) + gap * Double(fields.count),
                    title.width(heading) + summaryWidth + 2 * pad)
    var picture = OverlayPicture(size: NSSize(width: width, height: body + rowHeight * Double(rows.count) + pad))
    let bar = overlayColor(widget.text("barColor"))
    let track = NSColor.white.withAlphaComponent(0.04)
    let barInset = 2.5 * scale
    let barRadius = 4 * scale
    let mutedName = OverlayTextStyle(font: name.font, color: name.color.withAlphaComponent(name.color.alphaComponent * 0.52))
    let mutedValue = OverlayTextStyle(font: value.font, color: value.color.withAlphaComponent(value.color.alphaComponent * 0.45))
    let peak = rows.map(\.total).max() ?? 0
    if !rows.isEmpty {
        picture.operations.append(.fill(NSRect(x: pad, y: body - dividerGap / 2, width: width - 2 * pad, height: 1),
                                        NSColor.white.withAlphaComponent(0.12), 0))
    }
    for (index, row) in rows.enumerated() {
        let top = body + Double(index) * rowHeight
        let barHeight = max(2, rowHeight - barInset * 2)
        picture.operations.append(.fill(NSRect(x: pad, y: top + barInset, width: width - 2 * pad, height: barHeight), track, barRadius))
        let ratio = peak > 0 ? min(1, max(0, row.total / peak)) : 0
        let barWidth = (width - 2 * pad) * ratio
        if barWidth > 0 {
            picture.operations.append(.fill(NSRect(x: pad, y: top + barInset, width: barWidth, height: barHeight), bar, barRadius))
        }
        let rowActive = row.total > 0 || (row.healing ?? 0) > 0
        picture.text(row.name, NSRect(x: pad + inset, y: top, width: nameWidth, height: rowHeight), rowActive ? name : mutedName)
    }
    picture.text(heading, NSRect(x: pad, y: pad, width: max(0, width - 2 * pad - summaryWidth), height: title.line), title)
    if let teamSummary = teamSummary {
        picture.text(teamSummary, NSRect(x: pad, y: pad, width: width - 2 * pad, height: title.line), summaryStyle, .right)
    }
    if headerHeight > 0 {
        var x = pad + inset + nameWidth
        for (index, field) in fields.enumerated() {
            x += gap
            picture.text(overlayLabel(field, chinese: chinese), NSRect(x: x, y: pad + title.line,
                             width: widths[index], height: headerHeight), header, .right)
            for (rowIndex, row) in rows.enumerated() {
                let cellText = overlayCell(row, field)
                let muted = cellText == "—" || cellText == "0" || cellText == "0/s" || cellText == "0.0%"
                picture.text(cellText, NSRect(x: x, y: body + Double(rowIndex) * rowHeight,
                                 width: widths[index], height: rowHeight), muted ? mutedValue : value, .right)
            }
            x += widths[index]
        }
    }
    return picture
}

func overlayStatus(_ text: String, widget: OverlayWidget, phase: String? = nil) -> OverlayPicture {
    let style = OverlayTextStyle(widget.object("text"), scale: widget.scale)
    let pad = 8 * widget.scale, vertical = 4 * widget.scale
    let dot = phase != nil ? 7 * widget.scale : 0
    let dotGap = phase != nil ? 6 * widget.scale : 0
    let textWidth = min(style.width(text), style.font.pointSize * 60)
    var picture = OverlayPicture(size: NSSize(width: textWidth + dot + dotGap + 2 * pad,
                                              height: style.line + 2 * vertical))
    if let phase = phase {
        picture.operations.append(.fill(NSRect(x: pad, y: vertical + (style.line - dot) / 2, width: dot, height: dot),
                                        overlayPhaseColor(phase), dot / 2))
    }
    picture.text(text, NSRect(x: pad + dot + dotGap, y: vertical, width: textWidth, height: style.line), style)
    return picture
}

func overlayCurve(_ history: OverlayHistory, widget: OverlayWidget, chinese: Bool) -> OverlayPicture {
    let scale = widget.scale, pad = 8 * scale, gap = 8 * scale
    let title = OverlayTextStyle(widget.object("title"), scale: scale)
    let axis = OverlayTextStyle(widget.object("axis"), scale: scale, monospacedDigits: true)
    let legendName = OverlayTextStyle(widget.object("axis"), scale: scale)
    let plotWidth = max(1, widget.number("width") * scale), plotHeight = max(1, widget.number("height") * scale)
    let window = max(1, widget.number("windowSeconds")), metric = widget.text("metric")
    let rawPalette = (widget.values["palette"] as? [String]).flatMap { $0.isEmpty ? nil : $0 } ?? ["#49CFF5"]
    let palette = rawPalette.map(overlayColor)
    let (start, series) = history.series(metric: metric, total: widget.text("series") == "total", window: window, limit: palette.count)
    let labels = series.map { $0.id == "total" ? overlayLabel("total", chinese: chinese) : $0.name }
    let suffix = metric == "damage" ? "" : "/s"
    let maximum = series.flatMap { $0.points.compactMap { $0.1 } }.max() ?? 1
    let magnitude = pow(10, floor(log10(max(1, maximum))))
    let ceiling = ([1.0, 2, 5, 10].first { $0 * magnitude >= maximum } ?? 10) * magnitude
    let topLabel = overlayGrouped(ceiling) + suffix
    let midLabel = overlayAxisValue(ceiling / 2) + suffix
    let zeroLabel = "0" + suffix
    let yAxisGap = 6 * scale
    let yAxisWidth = max(axis.width(topLabel), max(axis.width(midLabel), axis.width(zeroLabel)))
    let latestValues: [String] = series.map { line in
        let lastValue = line.points.last?.1
        return metric == "damage" ? overlayGrouped(lastValue) : overlayRate(lastValue, suffix: true)
    }
    let swatch = axis.font.pointSize * 2 / 3
    let legendNameWidth = min(axis.font.pointSize * 8.5, labels.map { legendName.width($0) }.max() ?? 0)
    let legendValWidth = latestValues.map { axis.width($0) }.max() ?? 0
    let legendWidth = labels.isEmpty ? 0 : gap + swatch + gap / 2 + legendNameWidth + gap / 2 + legendValWidth
    let plotTop = pad + title.line + 4 * scale
    let timeAxisHeight = plotWidth >= 140 * scale ? axis.line * 0.9 : 0
    let contentHeight = max(plotHeight + axis.line * 0.35 + timeAxisHeight, axis.line * Double(labels.count))
    var picture = OverlayPicture(size: NSSize(width: pad * 2 + yAxisWidth + yAxisGap + plotWidth + legendWidth,
                                              height: plotTop + contentHeight + pad))
    let plot = NSRect(x: pad + yAxisWidth + yAxisGap, y: plotTop, width: plotWidth, height: plotHeight)
    for step in 0...4 {
        let alpha: CGFloat = step == 4 ? 0.30 : 0.16
        picture.operations.append(.fill(NSRect(x: plot.minX, y: plot.minY + plot.height * Double(step) / 4,
                                              width: plot.width, height: 1), axis.color.withAlphaComponent(alpha)))
    }
    let legendValStyle = OverlayTextStyle(font: axis.font, color: axis.color.withAlphaComponent(min(1, axis.color.alphaComponent * 1.15)))
    for (index, line) in series.enumerated() {
        let color = palette[index % palette.count]
        var segment: [NSPoint] = []
        for (seconds, value) in line.points {
            if let value = value {
                segment.append(NSPoint(x: plot.minX + (seconds - start) / window * plot.width,
                                       y: plot.maxY - min(1, max(0, value / ceiling)) * plot.height))
            } else {
                if segment.count > 1 { picture.operations.append(.line(segment, color, widget.number("lineWidth") * scale)) }
                segment.removeAll(keepingCapacity: true)
            }
        }
        if segment.count > 1 { picture.operations.append(.line(segment, color, widget.number("lineWidth") * scale)) }
        let top = plot.minY + Double(index) * axis.line, left = plot.maxX + gap
        picture.operations.append(.fill(NSRect(x: left, y: top + (axis.line - swatch) / 2, width: swatch, height: swatch), color, max(1, 2 * scale)))
        picture.text(labels[index], NSRect(x: left + swatch + gap / 2, y: top,
                         width: legendNameWidth, height: axis.line), legendName)
        picture.text(latestValues[index], NSRect(x: left + swatch + gap / 2 + legendNameWidth + gap / 2, y: top,
                         width: legendValWidth, height: axis.line), legendValStyle, .right)
    }
    picture.text(overlayLabel(metric, chinese: chinese), NSRect(x: pad, y: pad,
                     width: picture.size.width - 2 * pad, height: title.line), title)
    picture.text("\(Int(window)) " + overlayLabel("seconds", chinese: chinese), NSRect(x: pad, y: pad,
                     width: picture.size.width - 2 * pad, height: title.line), title, .right)
    picture.text(topLabel,
                 NSRect(x: pad, y: max(pad + title.line, plot.minY - axis.line * 0.35), width: yAxisWidth, height: axis.line), axis, .right)
    if plot.height >= axis.line * 3 {
        let midStyle = OverlayTextStyle(font: axis.font, color: axis.color.withAlphaComponent(axis.color.alphaComponent * 0.72))
        picture.text(midLabel,
                     NSRect(x: pad, y: plot.minY + plot.height / 2 - axis.line / 2, width: yAxisWidth, height: axis.line), midStyle, .right)
    }
    if plot.height >= axis.line * 2 {
        let zeroStyle = OverlayTextStyle(font: axis.font, color: axis.color.withAlphaComponent(axis.color.alphaComponent * 0.65))
        picture.text(zeroLabel,
                     NSRect(x: pad, y: plot.maxY - axis.line * 0.65, width: yAxisWidth, height: axis.line), zeroStyle, .right)
    }
    if timeAxisHeight > 0 {
        let timeStyle = OverlayTextStyle(font: axis.font, color: axis.color.withAlphaComponent(axis.color.alphaComponent * 0.6))
        let unit = overlayLabel("seconds", chinese: chinese)
        let startTick = "\(Int(start.rounded()))" + unit
        let endTick = "\(Int((start + window).rounded()))" + unit
        let tickY = plot.maxY + 2 * scale
        picture.text(startTick, NSRect(x: plot.minX, y: tickY, width: plot.width / 2, height: axis.line), timeStyle, .left)
        picture.text(endTick, NSRect(x: plot.minX + plot.width / 2, y: tickY, width: plot.width / 2, height: axis.line), timeStyle, .right)
    }
    return picture
}

func overlayHead(_ row: LiveRow, widget: OverlayWidget, scale: Double, chinese: Bool) -> OverlayPicture? {
    let fields = widget.fields("fields")
    guard !fields.isEmpty else { return nil }
    let baseStyle = OverlayTextStyle(widget.object("text"), scale: scale)
    let labelStyle = OverlayTextStyle(font: baseStyle.font, color: baseStyle.color.withAlphaComponent(baseStyle.color.alphaComponent * 0.78))
    let valueStyle = OverlayTextStyle(widget.object("text"), scale: scale, monospacedDigits: true)
    let mutedStyle = OverlayTextStyle(font: valueStyle.font, color: valueStyle.color.withAlphaComponent(valueStyle.color.alphaComponent * 0.5))
    let pad = 7 * scale, vertical = 4 * scale, gap = 8 * scale
    let names = fields.map { overlayLabel($0, chinese: chinese) }
    let values = fields.map { overlayCell(row, $0, suffix: false) }
    let nameWidth = names.map { labelStyle.width($0) }.max() ?? 0
    let valueWidth = values.map { valueStyle.width($0) }.max() ?? 0
    var picture = OverlayPicture(size: NSSize(width: pad * 2 + nameWidth + gap + valueWidth,
                                              height: vertical * 2 + valueStyle.line * Double(fields.count)))
    for index in fields.indices {
        let top = vertical + Double(index) * valueStyle.line
        let cellText = values[index]
        let muted = cellText == "—" || cellText == "0" || cellText == "0.0%"
        picture.text(names[index], NSRect(x: pad, y: top, width: nameWidth, height: valueStyle.line), labelStyle)
        picture.text(cellText, NSRect(x: pad + nameWidth + gap, y: top, width: valueWidth, height: valueStyle.line),
                     muted ? mutedStyle : valueStyle, .right)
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

    override func mouseDown(with event: NSEvent) { pressed?(NSEvent.mouseLocation) }
    override func mouseDragged(with event: NSEvent) { dragged?(NSEvent.mouseLocation, false) }
    override func mouseUp(with event: NSEvent) { dragged?(NSEvent.mouseLocation, true) }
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
            case let .line(points, color, width):
                guard let first = points.first else { continue }
                let path = NSBezierPath(); path.move(to: first)
                points.dropFirst().forEach { path.line(to: $0) }
                path.lineWidth = max(0.5, width)
                path.lineCapStyle = .round; path.lineJoinStyle = .round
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
