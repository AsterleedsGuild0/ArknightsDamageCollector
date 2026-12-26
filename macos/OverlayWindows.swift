import AppKit

private final class WidgetPanel: NSPanel {
    override var canBecomeKey: Bool { false }
    override var canBecomeMain: Bool { false }
}

private final class OverlayWindow {
    let panel: WidgetPanel
    let canvas: OverlayCanvas
    var version = -1
    var natural = OverlayPicture(size: .zero)
    var compact: [CGFloat: OverlayPicture] = [:]
    var shownWidth: CGFloat?
    var drag: OverlayDrag?
    static let editHeader: CGFloat = 22

    init() {
        panel = WidgetPanel(contentRect: .zero, styleMask: [.borderless, .nonactivatingPanel],
                            backing: .buffered, defer: false)
        panel.isReleasedWhenClosed = false; panel.isOpaque = false
        panel.backgroundColor = .clear; panel.hasShadow = false
        panel.level = .floating; panel.hidesOnDeactivate = false
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .ignoresCycle, .stationary]
        panel.ignoresMouseEvents = true
        canvas = OverlayCanvas(frame: .zero); panel.contentView = canvas
    }
}

struct OverlayGameWindow {
    let pid: pid_t
    let space: OverlaySpace
    var frame: NSRect { space.client }
    var baseScale: Double { min(3, max(0.75, frame.height / 1080)) }

    func scaleLimit(width: Double?) -> Double {
        width.map { max(0.68, $0 / 200) / baseScale } ?? .infinity
    }

    static func find(runtime: ExistingRuntime?) -> OverlayGameWindow? {
        guard let runtime = runtime else { return nil }
        let apps = NSRunningApplication.runningApplications(withBundleIdentifier: clientIdentifier)
        guard apps.count == 1, let app = apps.first, !app.isHidden,
              let url = app.bundleURL, runtime.matches(url) else { return nil }
        return locate(pid: app.processIdentifier)
    }

    static func locate(pid: pid_t) -> OverlayGameWindow? {
        guard let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]],
              let mainScreen = NSScreen.screens.first else { return nil }
        let candidates = windows.compactMap { info -> NSRect? in
            guard (info[kCGWindowOwnerPID as String] as? NSNumber)?.int32Value == pid,
                  (info[kCGWindowLayer as String] as? NSNumber)?.intValue == 0,
                  let bounds = info[kCGWindowBounds as String] as? [String: Any],
                  let rect = CGRect(dictionaryRepresentation: bounds as CFDictionary), rect.width >= 320, rect.height >= 200 else { return nil }
            return NSRect(x: rect.minX, y: mainScreen.frame.maxY - rect.maxY, width: rect.width, height: rect.height)
        }
        guard let frame = candidates.max(by: { $0.width * $0.height < $1.width * $1.height }) else { return nil }
        func overlap(_ screen: NSScreen) -> CGFloat {
            let rect = screen.frame.intersection(frame)
            return rect.isNull ? 0 : rect.width * rect.height
        }
        let screen = NSScreen.screens.max(by: { overlap($0) < overlap($1) }) ?? mainScreen
        let fullScreen = abs(frame.width - screen.frame.width) < 4 && abs(frame.height - screen.frame.height) < 4
            && abs(frame.minX - screen.frame.minX) < 4 && abs(frame.minY - screen.frame.minY) < 4
        let client = fullScreen ? frame : NSWindow.contentRect(forFrameRect: frame, styleMask: .titled)
        return OverlayGameWindow(pid: pid, space: OverlaySpace(client: client, frame: frame,
                                                              work: screen.visibleFrame, monitor: screen.frame))
    }
}

/// Passive AppKit panels. They never activate the game or the GUI and own no game resources.
final class NativeOverlay {
    let configuration: OverlayConfiguration
    let history = OverlayHistory()
    private let preview = OverlayHistory()
    private var windows: [String: OverlayWindow] = [:]
    private var timer: Timer?
    private var version = 0
    private var configured = false
    private var editing = false
    private var chinese: Bool
    private var game: OverlayGameWindow?
    private let locateGame: () -> OverlayGameWindow?
    private var lastVisible: Bool?
    private let parentPID = getppid()
    private let onLayout: (UInt64, String, [String: Double]) -> Void

    init(resources: URL, language: String, locateGame: @escaping () -> OverlayGameWindow?,
         onLayout: @escaping (UInt64, String, [String: Double]) -> Void) throws {
        self.locateGame = locateGame
        configuration = try OverlayConfiguration(data: Data(contentsOf: resources.appendingPathComponent("overlay-defaults.json")))
        chinese = language == "zh-CN"; self.onLayout = onLayout
        makePreview()
        timer = Timer.scheduledTimer(withTimeInterval: 0.25, repeats: true) { [weak self] _ in self?.refresh() }
    }

    func accept(_ value: LivePresentation) {
        history.observe(value, now: ProcessInfo.processInfo.systemUptime)
        version += 1; refresh()
    }

    func configure(_ value: [String: Any]) {
        configuration.replace(value); configured = true; version += 1; refresh()
    }

    func update(_ value: OverlayUpdate) {
        let explicit = configuration.update(value)
        for (id, coords) in explicit {
            windows[id]?.drag?.baseline.rebase(coords)
        }
        configured = true; version += 1; refresh()
    }

    func edit(_ on: Bool) {
        editing = on
        for (id, window) in windows { finishDrag(id, window) }
        version += 1; refresh()
    }

    func language(_ value: String) {
        chinese = value == "zh-CN"; makePreview(); version += 1; refresh()
    }

    func close() {
        timer?.invalidate(); timer = nil
        hideAll()
        windows.values.forEach { $0.panel.close() }; windows.removeAll()
    }

    private func makePreview() {
        for step in 1...24 {
            let rows = (0..<3).map { index -> LiveRow in
                let amount = Double((index + 1) * step * 100)
                let dps = Double((index + 1) * 50) + sin(Double(step + index) / 3) * 25
                return LiveRow(id: "char_preview_\(index)", name: chinese ? "示例干员 \(index + 1)" : "Example \(index + 1)",
                    total: amount, averageDps: amount / Double(step), recentDps: dps,
                    healing: amount / 2, averageHps: amount / 2 / Double(step), recentHps: dps / 2,
                    physical: amount, arts: 0, trueDamage: 0, elemental: 0, share: Double(index + 1) / 6)
            }.reversed()
            var value = LivePresentation(phase: "live", gameSeconds: Double(step), round: 1)
            value.rows = Array(rows)
            value.recentDps = rows.compactMap(\.recentDps).reduce(0, +)
            value.recentHps = rows.compactMap(\.recentHps).reduce(0, +)
            preview.observe(value, now: 0)
        }
    }

    private func refresh() {
        guard configured, let game = locateGame() else { hideAll(); return }
        // A move only changes anchors and fitting widths. The natural drawing
        // scale depends on client height; chart legend placement also depends on width.
        if self.game?.frame.size != game.frame.size { version += 1 }
        self.game = game
        let front = NSWorkspace.shared.frontmostApplication?.processIdentifier
        let focusAllowed = front == game.pid || (editing && (front == parentPID || front == getpid()))
        guard focusAllowed else { hideAll(); return }
        let hasData = history.visible(keepSeconds: configuration.keepSeconds, now: ProcessInfo.processInfo.systemUptime)
        if lastVisible != hasData { version += 1; lastVisible = hasData }
        let examples = editing && !hasData
        for id in ["meter", "status", "curve"] {
            let widget = configuration.widget(id)
            guard widget.enabled, id == "status" || hasData || editing else {
                if let window = windows[id] { finishDrag(id, window); window.panel.orderOut(nil) }
                continue
            }
            let window = ownedWindow(id)
            if window.version != version {
                window.natural = picture(widget, in: game, examples: examples)
                window.compact.removeAll()
                window.shownWidth = nil
                window.canvas.picture = window.natural
                window.canvas.background = overlayColor(widget.text("background"))
                window.canvas.editTitle = editing ? overlayLabel(id, chinese: chinese) : nil
                window.canvas.needsDisplay = true; window.version = version
            }
            window.panel.alphaValue = widget.number("opacity")
            window.panel.ignoresMouseEvents = !editing
        }
        place(in: game)
        refreshHeads(game)
    }

    private func picture(_ original: OverlayWidget, in game: OverlayGameWindow, examples: Bool,
                         width: Double? = nil) -> OverlayPicture {
        var values = original.values
        values["scale"] = min(original.scale, game.scaleLimit(width: width)) * game.baseScale
        let widget = OverlayWidget(id: original.id, values: values)
        let source = examples ? preview : history
        switch widget.id {
        case "meter": return overlayMeter(source.latest, widget: widget, chinese: chinese, maxWidth: width)
        case "curve": return overlayCurve(source, widget: widget, chinese: chinese,
                                          maxWidth: width, availableWidth: game.frame.width)
        default:
            let status = examples ? overlayLabel("preview", chinese: chinese) :
                [overlayLabel(history.latest.phase, chinese: chinese),
                 history.latest.diagnostic?.message(chinese: chinese),
                 history.latest.detail].compactMap { $0 }.joined(separator: " · ")
            return overlayStatus(status, widget: widget, phase: examples ? "live" : history.latest.phase, maxWidth: width)
        }
    }

    // A drag needs only the cached pictures and window geometry, not another window lookup.
    private func place(in game: OverlayGameWindow) {
        let items = ["meter", "status", "curve"].compactMap { id -> OverlaySpace.Item? in
            guard let window = windows[id], id == "status" || lastVisible == true || editing else { return nil }
            let widget = configuration.widget(id)
            guard widget.enabled else { return nil }
            let position = OverlayPosition(widget)
            let header = editing ? OverlayWindow.editHeader : 0
            var size = window.natural.size
            size.height += header
            var item = OverlaySpace.Item(id: id, position: position, size: size)
            let widths = game.space.compactWidths(for: position.dock, natural: size.width)
            // Keep only the current margins while the game window moves or resizes.
            window.compact = window.compact.filter { widths.values.contains($0.key) }
            for (side, width) in widths {
                if window.compact[width] == nil {
                    window.compact[width] = picture(widget, in: game, examples: editing && lastVisible != true, width: width)
                }
                if let compact = window.compact[width] {
                    item.compactSizes[side] = CGSize(width: width, height: compact.size.height + header)
                }
            }
            return item
        }
        let targets = game.space.targets(items)
        for item in items {
            guard let window = windows[item.id], let frame = targets[item.id] else { continue }
            let outside = frame.maxX <= game.space.frame.minX || frame.minX >= game.space.frame.maxX
            let shownWidth = outside && window.compact[frame.width] != nil ? frame.width : nil
            if shownWidth != window.shownWidth {
                window.canvas.picture = shownWidth.flatMap { window.compact[$0] } ?? window.natural
                window.shownWidth = shownWidth
                window.canvas.needsDisplay = true
            }
            if editing && lastVisible != true {
                let title = overlayLabel(item.id, chinese: chinese)
                let example = overlayLabel(frame.width < 160 ? "previewShort" : "preview", chinese: chinese)
                window.canvas.editTitle = title + " · " + example
            }
            if window.panel.frame != frame { window.panel.setFrame(frame, display: true) }
            if !window.panel.isVisible { window.panel.orderFrontRegardless() }
        }
    }

    private func refreshHeads(_ game: OverlayGameWindow) {
        let widget = configuration.widget("heads")
        var shown = Set<String>()
        if widget.enabled, history.latest.phase == "live", let placement = history.latest.board,
           let camera = OverlayCamera(placement: placement, size: game.frame.size) {
            var copiesById: [String: Int] = [:]
            for unit in placement.units { copiesById[unit.key, default: 0] += 1 }
            for (index, unit) in placement.units.enumerated() {
                guard let row = history.latest.rows.first(where: { $0.id == unit.key }) else { continue }
                let spot = camera.spot(unit)
                // Same tile-relative scale and offset convention as the upstream labels.
                let scale = widget.scale * game.baseScale
                guard scale.isFinite, scale > 0,
                      let picture = overlayHead(row, widget: widget, scale: scale, chinese: chinese,
                                                totalHealing: history.latest.totalHealing,
                                                copies: copiesById[unit.key] ?? 1) else { continue }
                let x = spot.point.x - picture.size.width / 2
                let y = spot.point.y - spot.tile * 1.3 - picture.size.height - widget.number("offsetY") * scale
                guard x >= 0, y >= 0, x + picture.size.width <= game.frame.width, y + picture.size.height <= game.frame.height else { continue }
                let id = "head-\(index)", window = ownedWindow(id)
                shown.insert(id)
                if window.version != version {
                    window.canvas.picture = picture; window.canvas.background = overlayColor(widget.text("background"))
                    window.canvas.needsDisplay = true; window.version = version
                }
                window.panel.alphaValue = widget.number("opacity"); window.panel.ignoresMouseEvents = true
                let frame = NSRect(x: game.frame.minX + x, y: game.frame.maxY - y - picture.size.height,
                                   width: picture.size.width, height: picture.size.height)
                if window.panel.frame != frame { window.panel.setFrame(frame, display: true) }
                if !window.panel.isVisible { window.panel.orderFrontRegardless() }
            }
        }
        for (id, window) in windows where id.hasPrefix("head-") && !shown.contains(id) { window.panel.orderOut(nil) }
    }

    private func ownedWindow(_ id: String) -> OverlayWindow {
        if let window = windows[id] { return window }
        let window = OverlayWindow(); window.panel.title = "Arknights · \(id)"
        if ["meter", "status", "curve"].contains(id) {
            window.canvas.pressed = { [weak self, weak window] point in
                guard let self = self, self.editing, let window = window else { return }
                window.drag = OverlayDrag(press: point, panel: window.panel.frame,
                                          baseline: OverlayPosition(self.configuration.widget(id)))
            }
            window.canvas.dragged = { [weak self, weak window] point, finished in
                guard let self = self, self.editing, let window = window, window.drag != nil,
                      let game = self.game else { return }
                var naturalSize = window.natural.size
                naturalSize.height += OverlayWindow.editHeader
                if let position = window.drag?.move(to: point, in: game.space, naturalSize: naturalSize) {
                    self.configuration.move(id, x: position.x, y: position.y, dock: position.dock, dockY: position.dockY)
                    self.place(in: game)
                }
                if finished { self.finishDrag(id, window); self.refresh() }
            }
            window.canvas.scrolled = { [weak self, weak window] amount in
                guard let self, self.editing, let window, window.drag == nil, let game = self.game else { return }
                let previous = self.configuration.widget(id).scale
                let limit = game.scaleLimit(width: window.shownWidth.map { Double($0) })
                guard amount != 0, limit > 0.25, amount < 0 || previous < limit else { return }
                let scale = min(limit, min(previous, limit) * pow(1.1, amount))
                let layout = self.configuration.move(id, scale: scale)
                guard self.configuration.widget(id).scale != previous else { return }
                self.version += 1; self.refresh(); self.onLayout(self.configuration.revision, id, layout)
            }
        }
        windows[id] = window; return window
    }

    private func hideAll() {
        for (id, window) in windows {
            finishDrag(id, window)
            window.panel.orderOut(nil)
        }
    }

    private func finishDrag(_ id: String, _ window: OverlayWindow) {
        guard let drag = window.drag else { return }
        let baseline = drag.baseline.fields
        let changes = OverlayPosition(configuration.widget(id)).fields.filter { baseline[$0.key] != $0.value }
        window.drag = nil
        if !changes.isEmpty { onLayout(configuration.revision, id, changes) }
    }
}
