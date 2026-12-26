import AppKit

func checkDocking(resources: URL, expect: (Bool, String) throws -> Void) throws {
    let source = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
        .appendingPathComponent("../../overlay/docking-cases.json")
    let cases = try JSONSerialization.jsonObject(with: Data(contentsOf: source)) as! [[String: Any]]
    let config = try OverlayConfiguration(data: Data(contentsOf: resources.appendingPathComponent("overlay-defaults.json")))
    let ids = ["meter", "status", "curve"]
    // The same fixture uses screen pixels increasing down on Windows. Flip into AppKit points.
    func screenRect(_ bounds: [Double]) -> CGRect {
        CGRect(x: bounds[0], y: -bounds[3], width: bounds[2] - bounds[0], height: bounds[3] - bounds[1])
    }
    for test in cases {
        let work = test["work"] as! [Double]
        let space = OverlaySpace(client: CGRect(x: 400, y: -700, width: 800, height: 600),
            frame: CGRect(x: 396, y: -704, width: 808, height: 634),
            work: screenRect(work), monitor: (test["monitor"] as? [Double]).map(screenRect))
        let raw = test["items"] as! [[String: Any]]
        config.replace(["widgets": Dictionary(uniqueKeysWithValues: zip(ids, raw))])
        let items = zip(ids, raw).map { id, fields -> OverlaySpace.Item in
            let size = fields["size"] as! [Double]
            return OverlaySpace.Item(id: id, position: OverlayPosition(config.widget(id)),
                                     size: CGSize(width: size[0], height: size[1]))
        }
        let targets = space.targets(items)
        for (id, fields) in zip(ids, raw) {
            let at = fields["at"] as! [Double]
            let target = targets[id]!
            try expect(abs(target.minX - at[0]) < 0.001 && abs(target.maxY + at[1]) < 0.001,
                       "\(test["name"]!) (\(id)): \(target)")
        }
    }

    // Both charts cannot stack on the right. Reflow the second at the left margin's width.
    do {
        let client = screenRect([130, 60, 1154, 636])
        let space = OverlaySpace(client: client, frame: client, work: screenRect([0, 0, 1366, 728]))
        var position = OverlayPosition(config.widget("meter"))
        position.dock = .auto
        try expect(space.compactWidths(for: .auto, natural: 300) == [0: 124, 1: 206],
                   "Each margin supplies its own width")
        let meter = OverlaySpace.Item(id: "meter", position: position, size: CGSize(width: 314, height: 263),
            compactSizes: [0: CGSize(width: 124, height: 377), 1: CGSize(width: 206, height: 419)])
        let curve = OverlaySpace.Item(id: "curve", position: position, size: CGSize(width: 382, height: 280),
            compactSizes: [0: CGSize(width: 124, height: 312), 1: CGSize(width: 206, height: 346)])
        let targets = space.targets([meter, curve])
        try expect(targets["meter"]?.minX == 1160 && targets["curve"]?.minX == 0 &&
                   targets["curve"]?.size == curve.compactSizes[0],
                   "The curve fits in the narrower left margin when the right column is full")
    }
    do {
        let client = screenRect([110, 70, 1390, 790])
        let space = OverlaySpace(client: client, frame: client, work: screenRect([0, 0, 1536, 824]))
        var position = OverlayPosition(config.widget("meter"))
        position.dock = .right
        let natural = CGSize(width: 257, height: 137)
        for intermediate in [false, true] {
            var drag = OverlayDrag(press: CGPoint(x: 1416, y: -160), panel: screenRect([1396, 150, 1536, 425]),
                                   baseline: position)
            if intermediate {
                _ = drag.move(to: CGPoint(x: 1330, y: -620), in: space, naturalSize: natural)
            }
            let drop = drag.move(to: CGPoint(x: 1250, y: -650), in: space, naturalSize: natural)!
            try expect(drop.dock == .inside && abs(drop.x * 1280 + 110 - 1133) < 0.001 &&
                       abs(drop.y * 720 + 70 - 640) < 0.001,
                       "Dropping a compact panel inside uses the full layout even without a drag event")
        }
    }

    do {
        let client = screenRect([146, 70, 1426, 790])
        let natural = CGSize(width: 257, height: 137)
        let compact = CGSize(width: 140, height: 275)
        let wide = OverlaySpace(client: client, frame: client, work: screenRect([0, 0, 1920, 1040]))
        let narrow = OverlaySpace(client: client, frame: client, work: screenRect([0, 0, 1500, 1040]))
        // Start inside, or on a compact panel before more desktop space becomes available.
        for wasCompact in [false, true] {
            var position = OverlayPosition(config.widget("meter"))
            position.dock = wasCompact ? .left : .inside
            let panel = screenRect(wasCompact ? [0, 150, 140, 425] : [159, 150, 416, 287])
            var drag = OverlayDrag(press: CGPoint(x: panel.minX + 20, y: -160), panel: panel, baseline: position)
            _ = drag.move(to: CGPoint(x: 100, y: -650), in: narrow, naturalSize: natural)
            let drop = drag.move(to: CGPoint(x: 70, y: -650), in: wide, naturalSize: natural)!
            let item = OverlaySpace.Item(id: "meter", position: drop, size: natural, compactSizes: [0: compact])
            try expect(drop.dock == .left && wide.targets([item])["meter"] == screenRect([1432, 640, 1689, 777]) &&
                       narrow.targets([item])["meter"] == screenRect([0, 515, 140, 790]),
                       "Only the chosen panel size limits the vertical drop")
        }
    }

    // Exercise real AppKit panels and mouse event handlers on a virtual, offscreen game frame.
    // Send events only to these views; no global pointer movement or game session is needed.
    var work = CGRect(x: -12000, y: 0, width: 2400, height: 1000)
    var client = CGRect(x: -11300, y: 100, width: 1000, height: 720)
    var border = CGSize(width: 4, height: 4)
    var available = true
    var reports = [OverlayLayoutReport]()
    let overlay = try NativeOverlay(resources: resources, language: "en", locateGame: {
        guard available, let front = NSWorkspace.shared.frontmostApplication else { return nil }
        let outer = client.insetBy(dx: -border.width, dy: -border.height)
        let space = OverlaySpace(client: client, frame: outer, work: work)
        return OverlayGameWindow(pid: front.processIdentifier, space: space)
    }) { revision, id, fields in
        reports.append(OverlayLayoutReport(revision: revision, layout: [id: fields]))
    }
    defer { overlay.close() }
    overlay.configure(["widgets": ["meter": ["x": 0.25, "y": 0.2]]])
    overlay.edit(true)
    guard let panel = NSApp.windows.first(where: { $0.title == "Arknights · meter" }),
          let view = panel.contentView as? OverlayCanvas else { throw DPSFailure.message("Missing live AppKit preview panel") }
    func send(_ type: NSEvent.EventType, _ point: CGPoint) {
        let event = NSEvent.mouseEvent(with: type, location: panel.convertPoint(fromScreen: point),
            modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: panel.windowNumber,
            context: nil, eventNumber: 0, clickCount: 1, pressure: 1)!
        panel.sendEvent(event)
    }
    func press() { send(.leftMouseDown, CGPoint(x: panel.frame.minX + 20, y: panel.frame.maxY - 10)) }
    func update(_ revision: Int, _ meter: [String: Any]) throws {
        let data = try JSONSerialization.data(withJSONObject: ["revision": revision, "config": ["widgets": ["meter": meter]]])
        overlay.update(OverlayUpdate(data: data)!)
    }
    let inside = panel.frame
    try expect(client.contains(inside) && !panel.isKeyWindow && !panel.ignoresMouseEvents,
               "Editing opens an interactive non-activating panel inside the game: \(inside)")
    let right = CGPoint(x: client.maxX + 40, y: client.maxY - 298)
    press()
    send(.leftMouseDragged, CGPoint(x: client.midX, y: client.midY))
    send(.leftMouseDragged, right)
    send(.leftMouseUp, right)
    try expect(panel.frame.minX == client.maxX + 10 && reports.last?.layout["meter"] == ["dock": 2, "dockY": 0.4],
               "Right drag preserves inside coordinates and reports only the dock: \(panel.frame), \(reports)")
    press()
    send(.leftMouseUp, CGPoint(x: panel.frame.minX + 20, y: panel.frame.maxY - 82))
    try expect(reports.last?.layout["meter"] == ["dockY": 0.5], "Vertical drop saves only outside height")
    let saved = overlay.configuration.value
    try update(1, ["dock": 0])
    try expect(panel.frame == inside, "Selecting inside restores the pre-drag position")
    overlay.configure(saved)
    try expect(panel.frame.minX == client.maxX + 10 && panel.frame.maxY == client.midY, "Reload restores side and height")
    client.origin.x = work.maxX - client.width - 12
    overlay.language("zh-CN")
    try expect(panel.frame.maxX == client.minX - 10 && overlay.configuration.widget("meter").number("dock") == 2,
               "Moving the game to the right edge uses the other side without saving it")
    client = work.insetBy(dx: 4, dy: 10)
    overlay.language("en")
    try expect(client.contains(panel.frame) && reports.count == 2, "No space temporarily returns inside without a report")
    client = CGRect(x: -11200, y: 125, width: 900, height: 600)
    overlay.language("en")
    try expect(panel.frame.minX == client.maxX + 10 && panel.frame.maxY == client.midY,
               "Resizing restores the requested side with a proportional height")
    press()
    send(.leftMouseUp, CGPoint(x: client.midX + 20, y: client.maxY - 160))
    try expect(reports.last?.layout["meter"] == ["dock": 0, "x": 0.5, "y": 0.25] && client.contains(panel.frame),
               "A quick drag back inside releases the anchor")
    press()
    let left = CGPoint(x: client.minX - 30, y: client.midY - 10)
    send(.leftMouseDragged, left)
    try expect(panel.frame.maxX == client.minX - 10, "Left drag snaps before release")
    try update(2, ["dock": 3, "scale": 1.1])
    send(.leftMouseUp, left)
    try expect(overlay.configuration.widget("meter").number("dock") == 3 && reports.count == 3,
               "A stationary mouse-up cannot undo an explicit form change")
    view.scrolled?(1)
    try expect(reports.last?.layout["meter"]?.count == 1 && reports.last?.layout["meter"]?["scale"] != nil,
               "Scaling while docked does not overwrite the anchor")
    try update(3, ["dock": 0, "x": 0.2, "y": 0.3])
    let originalPress = CGPoint(x: panel.frame.minX + 20, y: panel.frame.maxY - 10)
    press()
    send(.leftMouseDragged, CGPoint(x: client.midX, y: client.midY))
    try update(4, ["x": 0.01])
    send(.leftMouseUp, originalPress)
    try expect(reports.last?.revision == 4 && reports.last?.layout["meter"] == ["x": 0.2],
               "Returning to the press after a form reset saves only the newly moved axis")
    // 1512-point Mac desktop with the 1280-point game at x=55. A full table cannot
    // possibly fit in the 177-point margin, but the small status panel can.
    work = CGRect(x: -12000, y: 0, width: 1512, height: 874)
    border = CGSize(width: 0, height: 14)
    client = CGRect(x: work.minX + 55, y: 90, width: 1280, height: 728)
    overlay.language("zh-CN")
    overlay.configure(["widgets": [
        "meter": ["scale": 1.1025, "columns": ["hps": true]],
        "status": ["dock": 2], "curve": ["enabled": true, "dock": 2, "dualAxis": true]
    ]])
    let natural = panel.frame.size
    press()
    let outside = CGPoint(x: client.maxX + 30, y: client.midY)
    let start = CGPoint(x: panel.frame.minX + 20, y: panel.frame.maxY - 10)
    for step in 1...25 {
        let t = CGFloat(step) / 25
        send(.leftMouseDragged, CGPoint(x: start.x + (outside.x - start.x) * t, y: start.y + (outside.y - start.y) * t))
    }
    send(.leftMouseUp, outside)
    let panels = NSApp.windows.filter { $0.isVisible && $0.contentView is OverlayCanvas }
    try expect(panels.count == 3 && panels.allSatisfy {
        $0.frame.minX == client.maxX + 6 && work.contains($0.frame)
    }, "The full meter, curve and status dock outside in a 177-point margin: \(panels.map(\.frame))")
    for window in panels {
        try expect(panels.allSatisfy { $0 === window || !window.frame.intersects($0.frame) },
                   "Reflowed panels stack without covering each other")
    }
    try expect(panel.frame.width == 171 && natural.width > panel.frame.width &&
               overlay.configuration.widget("meter").scale == 1.1025, "Fit only the displayed table, not its saved scale")
    client.origin.x = work.minX + 116
    overlay.language("zh-CN")
    try expect(panel.frame.width == 110 && panel.frame.minX == client.maxX + 6, "A centered game fits a narrower column")
    let reportCount = reports.count
    for _ in 0..<10 { view.scrolled?(1) }
    try expect(reports.count == reportCount && overlay.configuration.widget("meter").scale == 1.1025,
               "Scrolling above the fitted width cannot silently enlarge the saved scale")
    client.origin.x = work.minX + 55
    overlay.language("zh-CN")
    try expect(panel.frame.width == 171 && panel.frame.minX == client.maxX + 6, "Moving the game restores the available width")
    press()
    send(.leftMouseUp, CGPoint(x: client.midX, y: client.midY))
    try expect(client.contains(panel.frame) && panel.frame.size == natural &&
               overlay.configuration.widget("meter").number("dock") == 0, "Undocking restores the full table")
    overlay.edit(false)
    try expect(!panel.isVisible, "Preview disappears outside edit mode without live data")
    let status = NSApp.windows.first(where: { $0.title == "Arknights · status" })
    try expect(status?.ignoresMouseEvents == true && status?.isKeyWindow == false, "Status remains click-through")
    overlay.configure(["widgets": [
        "meter": ["x": 0.35, "dock": 2, "dockY": 0.4, "scale": 1.1025, "maxRows": 12, "columns": ["hps": true]],
        "status": ["dock": 2], "curve": ["enabled": true, "dock": 2, "dualAxis": true]
    ]])
    for count in [10, 12] {
        var sample = LivePresentation(phase: "live", gameSeconds: 88, round: 1, groupState: "active")
        for i in 1...count {
            sample.rows.append(LiveRow(id: "char_\(i)", name: "Operator \(i)", total: Double(i * 100000), averageDps: 2000,
                recentDps: Double(i * 1050), healing: Double(i * 300), averageHps: 3, recentHps: Double(i * 150),
                physical: 0, arts: 0, trueDamage: 0, elemental: 0, share: 0.084))
        }
        sample.recentDps = 75890
        sample.recentHps = 12520
        overlay.accept(sample)
        sample.gameSeconds = 90
        overlay.accept(sample)
        let frames = panels.map { "\($0.title): visible=\($0.isVisible), frame=\($0.frame)" }
        try expect(panels.allSatisfy { $0.isVisible && $0.frame.minX == client.maxX + 6 && work.contains($0.frame) },
                   "All three panels stay outside with \(count) operators: client=\(client), work=\(work), \(frames)")
        let chart = panels.first { $0.title == "Arknights · curve" }?.contentView as? OverlayCanvas
        let labels = chart?.picture.operations.compactMap { op -> NSRect? in
            guard case let .text(name, rect, _, _) = op, name.hasPrefix("Operator ") else { return nil }
            return rect
        } ?? []
        try expect(labels.count == 2 * count && Set(labels.map(\.minY)).count == count && labels.allSatisfy { $0.width > 0 },
                   "Both compact legends keep all operator names in \(count) rows: \(labels)")
        let rates = view.picture.operations.compactMap { operation -> String? in
            guard case .text(let text, let rect, let style, _) = operation,
                  text.contains("HPS"), style.width(text) <= rect.width else { return nil }
            return text
        }
        try expect(rates.count == count + 1 && rates.contains("DPS 75,890  HPS 12,520"),
                   "All \(count) healing rates and the dual team summary fit without truncation")
    }
    config.replace([:])
    let restore = try JSONSerialization.data(withJSONObject: ["revision": 10, "config": ["widgets": [
        "meter": ["x": 0.01, "y": 0.2, "dock": 0, "dockY": -1, "maxRows": 12, "columns": ["hps": true]],
        "status": ["x": 0.01, "y": 0.16, "dock": 0, "dockY": -1],
        "curve": ["x": 0.7, "y": 0.05, "dock": 0, "dockY": -1, "enabled": true, "dualAxis": true]
    ]]])
    overlay.update(OverlayUpdate(data: restore)!)
    try expect(panels.allSatisfy { $0.isVisible && client.contains($0.frame) },
               "One update moves all three compact panels back inside the game")
    for id in ids {
        try expect(OverlayPosition(overlay.configuration.widget(id)).fields == OverlayPosition(config.widget(id)).fields,
                   "Restoring positions returns \(id) to the shared defaults")
    }
    try expect(overlay.configuration.widget("meter").scale == 1.1025 && panel.frame.width > 171,
               "The original scale and natural drawing width return with the meter")
    let defaults = try JSONSerialization.data(withJSONObject: ["revision": 11, "config": config.value])
    overlay.update(OverlayUpdate(data: defaults)!)
    try expect(overlay.configuration.widget("meter").scale == 1 &&
               !overlay.configuration.widget("curve").enabled &&
               panels.filter { $0.isVisible }.count == 2,
               "Full defaults also restore scale and disable the chart")
    available = false
    overlay.language("en")
    try expect(status?.isVisible == false, "Removing the target hides the panels")
}
