import AppKit

private final class WidgetPanel: NSPanel {
    override var canBecomeKey: Bool { false }
    override var canBecomeMain: Bool { false }
}

private final class OverlayWindow {
    let panel: WidgetPanel
    let canvas: OverlayCanvas
    var version = -1
    var dragOrigin: (point: NSPoint, frame: NSRect, press: [String: Double], baseline: [String: Double])?
    var dragChanges: [String: Double] = [:]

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
    let frame: NSRect

    static func find(runtime: ExistingRuntime?) -> OverlayGameWindow? {
        guard let runtime = runtime else { return nil }
        let apps = NSRunningApplication.runningApplications(withBundleIdentifier: clientIdentifier)
        guard apps.count == 1, let app = apps.first, !app.isHidden,
              let url = app.bundleURL, runtime.matches(url),
              let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]],
              let mainScreen = NSScreen.screens.first else { return nil }
        let candidates = windows.compactMap { info -> NSRect? in
            guard (info[kCGWindowOwnerPID as String] as? NSNumber)?.int32Value == app.processIdentifier,
                  (info[kCGWindowLayer as String] as? NSNumber)?.intValue == 0,
                  let bounds = info[kCGWindowBounds as String] as? [String: Any],
                  let rect = CGRect(dictionaryRepresentation: bounds as CFDictionary), rect.width >= 320, rect.height >= 200 else { return nil }
            let frame = NSRect(x: rect.minX, y: mainScreen.frame.maxY - rect.maxY, width: rect.width, height: rect.height)
            let fullScreen = NSScreen.screens.contains { screen in
                abs(frame.width - screen.frame.width) < 4 && abs(frame.height - screen.frame.height) < 4
                    && abs(frame.minX - screen.frame.minX) < 4 && abs(frame.minY - screen.frame.minY) < 4
            }
            return fullScreen ? frame : NSWindow.contentRect(forFrameRect: frame, styleMask: .titled)
        }
        guard let frame = candidates.max(by: { $0.width * $0.height < $1.width * $1.height }) else { return nil }
        return OverlayGameWindow(pid: app.processIdentifier, frame: frame)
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
    private var lastVisible: Bool?
    private let parentPID = getppid()
    private let locateGame: () -> OverlayGameWindow?
    private let onLayout: (UInt64, String, [String: Double]) -> Void

    init(resources: URL, language: String, locateGame: @escaping () -> OverlayGameWindow?,
         onLayout: @escaping (UInt64, String, [String: Double]) -> Void) throws {
        configuration = try OverlayConfiguration(data: Data(contentsOf: resources.appendingPathComponent("overlay-defaults.json")))
        chinese = language == "zh-CN"; self.onLayout = onLayout
        self.locateGame = locateGame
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
            guard let window = windows[id], var origin = window.dragOrigin else { continue }
            // Advance only axes explicitly persisted by the form save, matching upstream rebase semantics.
            for key in ["x", "y"] {
                if let persisted = coords[key] { origin.baseline[key] = persisted }
            }
            window.dragOrigin = origin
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
        if self.game?.frame != game.frame { version += 1 }
        self.game = game
        let front = NSWorkspace.shared.frontmostApplication?.processIdentifier
        let focusAllowed = front == game.pid || (editing && (front == parentPID || front == getpid()))
        guard focusAllowed else { hideAll(); return }
        let hasData = history.visible(keepSeconds: configuration.keepSeconds, now: ProcessInfo.processInfo.systemUptime)
        if lastVisible != hasData { version += 1; lastVisible = hasData }
        let examples = editing && !hasData
        let source = examples ? preview : history
        for id in ["meter", "status", "curve"] {
            let original = configuration.widget(id)
            var values = original.values
            values["scale"] = original.scale * min(3, max(0.75, game.frame.height / 1080))
            let widget = OverlayWidget(id: id, values: values)
            guard widget.enabled, id == "status" || hasData || editing else { windows[id]?.panel.orderOut(nil); continue }
            let window = ownedWindow(id)
            if window.version != version {
                let picture: OverlayPicture
                switch id {
                case "meter": picture = overlayMeter(source.latest, widget: widget, chinese: chinese)
                case "curve": picture = overlayCurve(source, widget: widget, chinese: chinese)
                default:
                    let status = examples ? overlayLabel("preview", chinese: chinese) :
                        [overlayLabel(history.latest.phase, chinese: chinese),
                         history.latest.diagnostic?.message(chinese: chinese),
                         history.latest.detail].compactMap { $0 }.joined(separator: " · ")
                    picture = overlayStatus(status, widget: widget, phase: examples ? "live" : history.latest.phase)
                }
                window.canvas.picture = picture
                window.canvas.background = overlayColor(widget.text("background"))
                window.canvas.editTitle = editing ? overlayLabel(id, chinese: chinese) + (examples ? " · " + overlayLabel("preview", chinese: chinese) : "") : nil
                window.canvas.needsDisplay = true; window.version = version
            }
            window.panel.alphaValue = widget.number("opacity")
            window.panel.ignoresMouseEvents = !editing
            if window.dragOrigin == nil {
                let size = NSSize(width: min(game.frame.width, window.canvas.picture.size.width),
                                  height: min(game.frame.height, window.canvas.picture.size.height + (editing ? 22 : 0)))
                let x = min(max(0, game.frame.width * widget.number("x")), max(0, game.frame.width - size.width))
                let y = min(max(0, game.frame.height * widget.number("y")), max(0, game.frame.height - size.height))
                let frame = NSRect(x: game.frame.minX + x, y: game.frame.maxY - y - size.height, width: size.width, height: size.height)
                if window.panel.frame != frame { window.panel.setFrame(frame, display: true) }
            }
            if !window.panel.isVisible { window.panel.orderFrontRegardless() }
        }
        refreshHeads(game)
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
                let scale = widget.scale * min(3, max(0.75, game.frame.height / 1080))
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
                let widget = self.configuration.widget(id)
                let initial = ["x": widget.number("x"), "y": widget.number("y")]
                window.dragOrigin = (point, window.panel.frame, initial, initial)
                window.dragChanges.removeAll()
            }
            window.canvas.dragged = { [weak self, weak window] point, finished in
                guard let self = self, self.editing, let window = window, let origin = window.dragOrigin,
                      let game = self.game else { return }
                // A release reports the current layout, including any form update received during
                // the gesture. Reapplying the last mouse position here would undo that update.
                if finished { self.finishDrag(id, window); self.refresh(); return }
                let maxX = max(game.frame.minX, game.frame.maxX - window.panel.frame.width)
                let maxY = max(game.frame.minY, game.frame.maxY - window.panel.frame.height)
                let x = max(game.frame.minX, min(origin.frame.minX + point.x - origin.point.x, maxX))
                let y = max(game.frame.minY, min(origin.frame.minY + point.y - origin.point.y, maxY))
                window.panel.setFrameOrigin(NSPoint(x: x, y: y))
                let movedX = point.x != origin.point.x || window.dragChanges["x"] != nil
                let movedY = point.y != origin.point.y || window.dragChanges["y"] != nil
                let normalizedX = point.x == origin.point.x ? origin.press["x"]! : (x - game.frame.minX) / game.frame.width
                let normalizedY = point.y == origin.point.y ? origin.press["y"]! : (game.frame.maxY - y - window.panel.frame.height) / game.frame.height
                window.dragChanges = self.configuration.move(id, x: movedX ? normalizedX : nil, y: movedY ? normalizedY : nil)
            }
            window.canvas.scrolled = { [weak self, weak window] amount in
                guard let self = self, self.editing, window?.dragOrigin == nil else { return }
                let previous = self.configuration.widget(id).scale
                let layout = self.configuration.move(id, scale: previous * pow(1.1, amount))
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
        guard let origin = window.dragOrigin else { return }
        let widget = configuration.widget(id)
        let changes = Dictionary(uniqueKeysWithValues: window.dragChanges.keys.compactMap { key -> (String, Double)? in
            let value = widget.number(key)
            return origin.baseline[key] == value ? nil : (key, value)
        })
        window.dragOrigin = nil; window.dragChanges.removeAll()
        if !changes.isEmpty { onLayout(configuration.revision, id, changes) }
    }
}
