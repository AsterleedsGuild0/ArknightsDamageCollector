import Foundation

// Keep the numeric values in sync with dockModes in the shared GUI.
enum OverlayDock: Double {
    case inside = 0, left, right, auto
}

struct OverlayPosition {
    var x: Double
    var y: Double
    var dock: OverlayDock
    var dockY: Double

    init(_ widget: OverlayWidget) {
        x = widget.number("x"); y = widget.number("y")
        dock = OverlayDock(rawValue: widget.number("dock")) ?? .inside
        dockY = overlayNumber(widget.values["dockY"]) ?? -1
    }

    var fields: [String: Double] { ["x": x, "y": y, "dock": dock.rawValue, "dockY": dockY] }

    mutating func rebase(_ fields: [String: Double]) {
        if let value = fields["x"] { x = value }
        if let value = fields["y"] { y = value }
        if let value = fields["dock"].flatMap(OverlayDock.init(rawValue:)) { dock = value }
        if let value = fields["dockY"] { dockY = value }
    }
}

/// All screen rectangles are in AppKit points. Saved y values measure down from the client top.
struct OverlaySpace {
    let client: CGRect
    let frame: CGRect
    let work: CGRect
    private let gap: CGFloat = 6

    init(client: CGRect, frame: CGRect, work: CGRect, monitor: CGRect? = nil) {
        self.client = client
        self.frame = frame
        let available = work.intersection(monitor ?? work)
        // A frame-sized work area leaves no space outside, restoring the inside anchors.
        self.work = available.intersects(frame) ? available : frame
    }

    struct Item {
        let id: String
        let position: OverlayPosition
        var size: CGSize
        var compactSizes: [Int: CGSize] = [:]
    }

    private var widths: [CGFloat] {
        [floor(frame.minX - work.minX - gap), floor(work.maxX - frame.maxX - gap)]
    }

    // Each margin can have a different width and therefore a different stacked height.
    func compactWidths(for dock: OverlayDock, natural: CGFloat) -> [Int: CGFloat] {
        guard dock != .inside else { return [:] }
        var compact = [Int: CGFloat]()
        for (side, width) in widths.enumerated() where width >= 96 && width < natural {
            compact[side] = width
        }
        return compact
    }

    func edge(_ x: CGFloat) -> OverlayDock {
        x < frame.minX ? .left : (x >= frame.maxX ? .right : .inside)
    }

    private func fit(_ item: Item, used: [CGFloat]) -> (Int, CGSize)? {
        let free = widths
        let first: Int
        switch item.position.dock {
        case .inside: return nil
        case .left: first = 0
        case .right: first = 1
        case .auto: first = free[1] >= free[0] ? 1 : 0
        }
        // Prefer full size on either side, then try each margin's own compact picture.
        for compact in [false, true] {
            for side in [first, 1 - first] {
                guard let size = compact ? item.compactSizes[side] : item.size else { continue }
                if size.width <= free[side], used[side] + size.height <= work.height { return (side, size) }
            }
        }
        return nil
    }

    func targets(_ items: [Item]) -> [String: CGRect] {
        var result = [String: CGRect]()
        for item in items {
            let size = CGSize(width: min(client.width, item.size.width), height: min(client.height, item.size.height))
            let x = min(max(0, client.width * item.position.x), client.width - size.width)
            let y = min(max(0, client.height * item.position.y), client.height - size.height)
            result[item.id] = CGRect(x: client.minX + x, y: client.maxY - y - size.height,
                                     width: size.width, height: size.height)
        }
        // Try the widest widgets first, then pack each column in preferred height order.
        let widest = max(0, widths.max() ?? 0)
        let docked = items.enumerated().filter { $0.element.position.dock != .inside }.sorted {
            let a = $0.element, b = $1.element
            let wa = min(a.size.width, widest), wb = min(b.size.width, widest)
            if wa != wb { return wa > wb }
            return a.position.dock != .auto && b.position.dock == .auto
        }
        guard !docked.isEmpty else { return result }
        var used: [CGFloat] = [0, 0]
        var columns = Array(repeating: [(item: Item, top: CGFloat, order: Int)](), count: 2)
        for (order, original) in docked {
            guard let (side, size) = fit(original, used: used) else { continue }
            var item = original
            item.size = size
            let anchor = item.position.dockY < 0 ? item.position.y : item.position.dockY
            let top = min(client.height * anchor, max(0, client.height - item.size.height))
            columns[side].append((item, top, order))
            used[side] += item.size.height + gap
        }
        for side in columns.indices {
            var next = client.maxY - work.maxY
            var remaining = used[side] - gap
            columns[side].sort { ($0.top, $0.order) < ($1.top, $1.order) }
            for (item, top, _) in columns[side] {
                // Leave enough space below for every following panel, including its gap.
                let y = max(next, min(top, client.maxY - work.minY - remaining))
                let x = side == 0 ? frame.minX - gap - item.size.width : frame.maxX + gap
                result[item.id] = CGRect(origin: CGPoint(x: x, y: client.maxY - y - item.size.height), size: item.size)
                next = y + item.size.height + gap
                remaining -= item.size.height + gap
            }
        }
        return result
    }
}

struct OverlayDrag {
    let press: CGPoint
    let panel: CGRect
    var baseline: OverlayPosition
    // A form save rebases the report, never the physical start of the gesture.
    private let original: OverlayPosition
    private var movedX = false, movedY = false
    private var last: CGPoint

    init(press: CGPoint, panel: CGRect, baseline: OverlayPosition) {
        self.press = press; self.panel = panel; self.baseline = baseline; original = baseline; last = press
    }

    mutating func move(to point: CGPoint, in space: OverlaySpace, naturalSize: CGSize) -> OverlayPosition? {
        // Ignore repeated release locations after a form update. A quick drop can also be
        // the first event at a new location, so use the actual release point.
        guard point != last else { return nil }
        last = point
        movedX = movedX || point.x != press.x
        movedY = movedY || point.y != press.y
        var position = baseline
        let client = space.client
        let edge = space.edge(point.x)
        // Inside always uses the natural picture. Outside, targets() clamps
        // the requested anchor with the height that fits the chosen column.
        let height = edge == .inside ? naturalSize.height : 0
        let top = client.maxY - panel.maxY - (point.y - press.y)
        let y = min(max(0, top), max(0, client.height - height)) / client.height
        if point == press && original.dock != .inside {
            position.dock = original.dock
            if movedY { position.dockY = original.dockY }
        } else if edge == .inside {
            let entering = original.dock != .inside
            position.dock = .inside
            if entering || point.x != press.x {
                let left = panel.minX - client.minX + (point.x - press.x)
                position.x = min(max(0, left), max(0, client.width - naturalSize.width)) / client.width
            } else if movedX { position.x = original.x }
            if entering || point.y != press.y { position.y = y }
            else if movedY { position.y = original.y }
        } else {
            // Keep Auto or the configured side when moving vertically on a fallback side.
            let same = position.dock != .inside && space.edge(press.x) == edge
            if !same { position.dock = edge }
            if !same || point.y != press.y { position.dockY = y }
        }
        return position
    }
}
