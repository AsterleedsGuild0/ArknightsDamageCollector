import AppKit

struct OverlayTextStyle {
    let font: NSFont
    let color: NSColor
    var line: CGFloat { ceil(font.pointSize * 1.5) }

    init(font: NSFont, color: NSColor) {
        self.font = font; self.color = color
    }

    init(_ source: [String: Any], scale: Double, fallbackSize: Double = 13) {
        let size = max(1, (overlayNumber(source["size"]) ?? fallbackSize) * scale)
        let bold = source["bold"] as? Bool == true
        let face = (source["font"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let base = (!face.isEmpty ? NSFont(name: face, size: size) : nil)
            ?? NSFont.systemFont(ofSize: size, weight: bold ? .bold : .regular)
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

func overlayMeter(_ snapshot: LivePresentation, widget: OverlayWidget, chinese: Bool) -> OverlayPicture {
    let scale = widget.scale, pad = 8 * scale, gap = 12 * scale, inset = 4 * scale
    let title = OverlayTextStyle(widget.object("title"), scale: scale)
    let name = OverlayTextStyle(widget.object("name"), scale: scale)
    let value = OverlayTextStyle(widget.object("value"), scale: scale)
    var headerSource = widget.object("value")
    headerSource["size"] = (overlayNumber(headerSource["size"]) ?? 16) * 0.75
    headerSource["bold"] = true; headerSource["color"] = widget.object("title")["color"]
    let header = OverlayTextStyle(headerSource, scale: scale)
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
    let rowHeight = max(name.line, value.line)
    let headerHeight = rows.isEmpty || fields.isEmpty ? 0 : header.line
    let body = pad + title.line + headerHeight
    let width = max(2 * pad + inset * 2 + nameWidth + widths.reduce(0, +) + gap * Double(fields.count), title.width(heading) + 2 * pad)
    var picture = OverlayPicture(size: NSSize(width: width, height: body + rowHeight * Double(rows.count) + pad))
    let bar = overlayColor(widget.text("barColor"))
    let barInset = 2 * scale
    let barRadius = 3 * scale
    let mutedValue = OverlayTextStyle(font: value.font, color: value.color.withAlphaComponent(value.color.alphaComponent * 0.5))
    if !rows.isEmpty {
        picture.operations.append(.fill(NSRect(x: pad, y: body - 1, width: width - 2 * pad, height: 1),
                                        NSColor.white.withAlphaComponent(0.12), 0))
    }
    for (index, row) in rows.enumerated() {
        let top = body + Double(index) * rowHeight
        let barWidth = (width - 2 * pad) * min(1, max(0, row.share))
        if barWidth > 0 {
            let barHeight = max(2, rowHeight - barInset * 2)
            picture.operations.append(.fill(NSRect(x: pad, y: top + barInset, width: barWidth, height: barHeight), bar, barRadius))
        }
        picture.text(row.name, NSRect(x: pad + inset, y: top, width: nameWidth, height: rowHeight), name)
    }
    picture.text(heading, NSRect(x: pad, y: pad, width: width - 2 * pad, height: title.line), title)
    if headerHeight > 0 {
        var x = pad + inset + nameWidth
        for (index, field) in fields.enumerated() {
            x += gap
            picture.text(overlayLabel(field, chinese: chinese), NSRect(x: x, y: pad + title.line,
                             width: widths[index], height: headerHeight), header, .right)
            for (rowIndex, row) in rows.enumerated() {
                let cellText = overlayCell(row, field)
                let cellStyle = cellText == "—" ? mutedValue : value
                picture.text(cellText, NSRect(x: x, y: body + Double(rowIndex) * rowHeight,
                                 width: widths[index], height: rowHeight), cellStyle, .right)
            }
            x += widths[index]
        }
    }
    return picture
}

func overlayStatus(_ text: String, widget: OverlayWidget) -> OverlayPicture {
    let style = OverlayTextStyle(widget.object("text"), scale: widget.scale)
    let pad = 8 * widget.scale, vertical = 4 * widget.scale
    var picture = OverlayPicture(size: NSSize(width: min(style.width(text), style.font.pointSize * 60) + 2 * pad,
                                              height: style.line + 2 * vertical))
    picture.text(text, NSRect(x: pad, y: vertical, width: picture.size.width - 2 * pad, height: style.line), style)
    return picture
}

func overlayCurve(_ history: OverlayHistory, widget: OverlayWidget, chinese: Bool) -> OverlayPicture {
    let scale = widget.scale, pad = 8 * scale, gap = 8 * scale
    let title = OverlayTextStyle(widget.object("title"), scale: scale)
    let axis = OverlayTextStyle(widget.object("axis"), scale: scale)
    let plotWidth = max(1, widget.number("width") * scale), plotHeight = max(1, widget.number("height") * scale)
    let window = max(1, widget.number("windowSeconds")), metric = widget.text("metric")
    let rawPalette = (widget.values["palette"] as? [String]).flatMap { $0.isEmpty ? nil : $0 } ?? ["#49CFF5"]
    let palette = rawPalette.map(overlayColor)
    let (start, series) = history.series(metric: metric, total: widget.text("series") == "total", window: window, limit: palette.count)
    let labels = series.map { $0.id == "total" ? overlayLabel("total", chinese: chinese) : $0.name }
    let swatch = axis.font.pointSize * 2 / 3
    let legendWidth = labels.isEmpty ? 0 : gap + swatch + gap / 2 + min(axis.font.pointSize * 10, labels.map { axis.width($0) }.max() ?? 0)
    var picture = OverlayPicture(size: NSSize(width: pad * 2 + plotWidth + legendWidth,
                           height: pad * 2 + title.line + max(plotHeight, axis.line * Double(labels.count))))
    let plot = NSRect(x: pad, y: pad + title.line, width: plotWidth, height: plotHeight)
    let maximum = series.flatMap { $0.points.compactMap { $0.1 } }.max() ?? 1
    let magnitude = pow(10, floor(log10(max(1, maximum))))
    let ceiling = ([1.0, 2, 5, 10].first { $0 * magnitude >= maximum } ?? 10) * magnitude
    for step in 0...4 {
        picture.operations.append(.fill(NSRect(x: plot.minX, y: plot.minY + plot.height * Double(step) / 4,
                                              width: plot.width, height: 1), axis.color.withAlphaComponent(0.25)))
    }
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
                         width: legendWidth - gap - swatch - gap / 2, height: axis.line), axis)
    }
    picture.text(overlayLabel(metric, chinese: chinese), NSRect(x: pad, y: pad,
                     width: picture.size.width - 2 * pad, height: title.line), title)
    picture.text("\(Int(window)) " + overlayLabel("seconds", chinese: chinese), NSRect(x: pad, y: pad,
                     width: picture.size.width - 2 * pad, height: title.line), title, .right)
    let suffix = metric == "damage" ? "" : "/s"
    picture.text(overlayGrouped(ceiling) + suffix,
                 NSRect(x: plot.minX + 2 * scale, y: plot.minY, width: max(0, plot.width - 4 * scale), height: axis.line), axis)
    if plot.height >= axis.line * 3 {
        let midStyle = OverlayTextStyle(font: axis.font, color: axis.color.withAlphaComponent(axis.color.alphaComponent * 0.72))
        picture.text(overlayAxisValue(ceiling / 2) + suffix,
                     NSRect(x: plot.minX + 2 * scale, y: plot.minY + plot.height / 2, width: max(0, plot.width - 4 * scale), height: axis.line), midStyle)
    }
    return picture
}

func overlayHead(_ row: LiveRow, widget: OverlayWidget, scale: Double, chinese: Bool) -> OverlayPicture? {
    let fields = widget.fields("fields")
    guard !fields.isEmpty else { return nil }
    let style = OverlayTextStyle(widget.object("text"), scale: scale)
    let pad = 6 * scale, vertical = 2 * scale, gap = 6 * scale
    let names = fields.map { overlayLabel($0, chinese: chinese) }
    let values = fields.map { overlayCell(row, $0, suffix: false) }
    let nameWidth = names.map { style.width($0) }.max() ?? 0
    let valueWidth = values.map { style.width($0) }.max() ?? 0
    var picture = OverlayPicture(size: NSSize(width: pad * 2 + nameWidth + gap + valueWidth,
                                              height: vertical * 2 + style.line * Double(fields.count)))
    for index in fields.indices {
        let top = vertical + Double(index) * style.line
        picture.text(names[index], NSRect(x: pad, y: top, width: nameWidth, height: style.line), style)
        picture.text(values[index], NSRect(x: pad + nameWidth + gap, y: top, width: valueWidth, height: style.line), style)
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
