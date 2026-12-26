import Foundation
import CoreFoundation

let overlayWidgetIDs = ["meter", "status", "curve", "heads"]
let overlayStatFields = ["damage", "dps", "hps", "share"]

struct OverlayUpdate {
    let revision: UInt64
    let config: [String: Any]

    init?(data: Data) {
        struct Envelope: Decodable { let revision: UInt64 }
        guard let envelope = try? JSONDecoder().decode(Envelope.self, from: data),
              let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let config = object["config"] as? [String: Any] else { return nil }
        revision = envelope.revision; self.config = config
    }
}

func overlayNumber(_ value: Any?) -> Double? {
    guard let number = value as? NSNumber, CFGetTypeID(number) != CFBooleanGetTypeID(),
          number.doubleValue.isFinite else { return nil }
    return number.doubleValue
}

struct OverlayWidget {
    let id: String
    let values: [String: Any]
    func number(_ name: String) -> Double { overlayNumber(values[name]) ?? 0 }
    func flag(_ name: String) -> Bool { values[name] as? Bool == true }
    func text(_ name: String) -> String { values[name] as? String ?? "" }
    func object(_ name: String) -> [String: Any] { values[name] as? [String: Any] ?? [:] }
    func fields(_ name: String) -> [String] {
        let fields = object(name)
        return overlayStatFields.filter { fields[$0] as? Bool == true }
    }
    var enabled: Bool { values["enabled"] as? Bool == true }
    var scale: Double { number("scale") }
}

/// Defaults are generated from gui/src/overlayConfig.ts, not a second platform-specific schema.
final class OverlayConfiguration {
    private let defaults: [String: Any]
    private let ranges: [String: [String: Double]]
    private(set) var value: [String: Any]
    private(set) var revision: UInt64 = 0

    init(data: Data) throws {
        guard let source = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let defaults = source["defaults"] as? [String: Any],
              let widgets = defaults["widgets"] as? [String: Any],
              overlayWidgetIDs.allSatisfy({ widgets[$0] is [String: Any] }),
              let ranges = source["ranges"] as? [String: [String: Double]] else {
            throw LiveDiagnostic.invalidDefaults
        }
        self.defaults = defaults; self.ranges = ranges; value = defaults
    }

    func replace(_ input: [String: Any]) {
        var input = input
        if var widgets = input["widgets"] as? [String: Any],
           var curve = widgets["curve"] as? [String: Any], curve["hps"] == nil {
            // A legacy single HPS chart used the flat palette; dual charts did not.
            // Copy raw fields before normalization so invalid slots use HPS defaults.
            var healing: [String: Any] = [:]
            healing["lineWidth"] = curve["lineWidth"]
            healing["smooth"] = curve["smooth"]
            let dual = curve["dualAxis"] as? NSNumber
            let explicitlyDual = dual.map { CFGetTypeID($0) == CFBooleanGetTypeID() && $0.boolValue } ?? false
            if curve["metric"] as? String == "hps", !explicitlyDual { healing["palette"] = curve["palette"] }
            curve["hps"] = healing
            widgets["curve"] = curve
            input["widgets"] = widgets
        }
        value = normalized(defaults, input, "") as? [String: Any] ?? defaults
    }

    // A form update replaces styling but preserves placed coordinates it did not edit.
    // Returns explicitly supplied coordinates per widget so an active drag can rebase its baseline.
    @discardableResult func update(_ update: OverlayUpdate) -> [String: [String: Double]] {
        let previousWidgets = value["widgets"] as? [String: Any] ?? [:]
        replace(update.config)
        var widgets = value["widgets"] as? [String: Any] ?? [:]
        let suppliedWidgets = update.config["widgets"] as? [String: Any] ?? [:]
        var explicit: [String: [String: Double]] = [:]
        for id in ["meter", "status", "curve"] {
            var widget = widgets[id] as? [String: Any] ?? [:]
            let previous = previousWidgets[id] as? [String: Any] ?? [:]
            let supplied = suppliedWidgets[id] as? [String: Any] ?? [:]
            for key in ["x", "y", "scale", "dock", "dockY"] {
                if overlayNumber(supplied[key]) == nil {
                    if let existing = previous[key] { widget[key] = existing }
                } else if let applied = overlayNumber(widget[key]) {
                    explicit[id, default: [:]][key] = applied
                }
            }
            widgets[id] = widget
        }
        value["widgets"] = widgets; revision = update.revision
        return explicit
    }

    func widget(_ id: String) -> OverlayWidget {
        let widgets = value["widgets"] as? [String: [String: Any]] ?? [:]
        return OverlayWidget(id: id, values: widgets[id] ?? [:])
    }

    var keepSeconds: Double { overlayNumber(value["keepSeconds"]) ?? 0 }

    @discardableResult func move(_ id: String, x: Double? = nil, y: Double? = nil,
                                 scale: Double? = nil, dock: OverlayDock? = nil,
                                 dockY: Double? = nil) -> [String: Double] {
        guard ["meter", "status", "curve"].contains(id) else { return [:] }
        var widgets = value["widgets"] as? [String: [String: Any]] ?? [:]
        var widget = widgets[id] ?? [:]
        var layout: [String: Double] = [:]
        for (key, input, minimum, maximum) in [("x", x, 0.0, 1.0), ("y", y, 0.0, 1.0),
                                              ("scale", scale, 0.25, 4.0)] {
            if let input = input, input.isFinite {
                layout[key] = min(maximum, max(minimum, input))
            }
        }
        if let dock = dock { layout["dock"] = dock.rawValue }
        if let dockY = dockY, dockY == -1 || (0...1).contains(dockY) { layout["dockY"] = dockY }
        for (key, field) in layout { widget[key] = field }
        widgets[id] = widget; value["widgets"] = widgets
        return layout
    }

    private func normalized(_ fallback: Any, _ input: Any?, _ key: String) -> Any {
        if let dictionary = fallback as? [String: Any] {
            let source = input as? [String: Any] ?? [:]
            return dictionary.mapValuesWithKeys { name, value in normalized(value, source[name], name) }
        }
        if let list = fallback as? [Any] {
            let source = input as? [Any] ?? []
            return list.enumerated().map { index, value in
                normalized(value, source.indices.contains(index) ? source[index] : nil, key)
            }
        }
        if let number = fallback as? NSNumber {
            if CFGetTypeID(number) == CFBooleanGetTypeID() {
                guard let input = input as? NSNumber, CFGetTypeID(input) == CFBooleanGetTypeID() else { return fallback }
                return input.boolValue
            }
            guard let input = overlayNumber(input) else { return fallback }
            if key == "dock" { return OverlayDock(rawValue: input)?.rawValue ?? fallback }
            if key == "dockY" { return (0...1).contains(input) ? input : fallback }
            let range = ranges[key]
            let minimum = range?["min"] ?? 0
            let maximum = range?["max"] ?? (key == "keepSeconds" ? 3600 : 1)
            let clamped = min(maximum, max(minimum, input))
            return range?["step"] == 1 ? clamped.rounded() : clamped
        }
        if let text = fallback as? String {
            guard let input = input as? String, input.count <= 256 else { return fallback }
            if key == "metric" { return ["dps", "hps", "damage"].contains(input) ? input : fallback }
            if key == "series" { return ["operators", "total"].contains(input) ? input : fallback }
            if text.hasPrefix("#") {
                return input.range(of: "\\A#[0-9a-fA-F]{6}([0-9a-fA-F]{2})?\\z", options: .regularExpression) != nil ? input : fallback
            }
            return input
        }
        return fallback
    }
}

private extension Dictionary where Key == String, Value == Any {
    func mapValuesWithKeys(_ transform: (String, Any) -> Any) -> [String: Any] {
        Dictionary(uniqueKeysWithValues: map { ($0.key, transform($0.key, $0.value)) })
    }
}
