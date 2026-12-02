import Foundation
import VendettaKit

#if DEBUG

// MARK: The resources plugin, as the mock serves it

/// The `resources` plugin (docs/dev/plugin-ui-resources.md): its nav entry and
/// its page from the fixtures its page builder makes (`MockResourcesFixture`),
/// with the figures moving every `MUX_RESOURCES_TICK` seconds (2; 0 keeps
/// them still) so a check can see nothing beside a figure moves; and the
/// Overview's Hosts row and warnings. Off unless `MUX_RESOURCES` names a variant:
///   MUX_RESOURCES=1          four hosts: arch with warnings, edge fine, mac unsupported, studio unreachable
///   MUX_RESOURCES=single     arch alone, open, as a page of one host is
///   MUX_RESOURCES=measuring  one host before its first sample
enum MockResources {
    nonisolated(unsafe) static var variant = ProcessInfo.processInfo.environment["MUX_RESOURCES"] ?? ""
    static var on: Bool { !variant.isEmpty && variant != "0" }
    nonisolated(unsafe) static var tick = Double(ProcessInfo.processInfo.environment["MUX_RESOURCES_TICK"] ?? "") ?? 2
    /// How many times the figures moved.
    nonisolated(unsafe) static var step = 0
    nonisolated(unsafe) static var ticking = false

    private static func parse(_ text: String) -> JSON { (try? JSON.parse(text)) ?? .null }

    /// The variant's nodes before any move.
    static var base: [String: JSON] {
        if variant == "measuring" { return parse(MockResourcesFixture.measuring)["nodes"].object ?? [:] }
        var nodes = parse(MockResourcesFixture.page)["nodes"].object ?? [:]
        if variant == "single" {
            // One host: its section open, the others gone.
            for key in Array(nodes.keys) where [":edge", ":mac", ":studio"].contains(where: { key.hasSuffix($0) || key.contains("\($0):") }) {
                nodes[key] = nil
            }
            nodes["hosts"] = ["kind": "stack", "axis": "column", "children": ["host:arch"]]
            if case .object(var host) = nodes["host:arch"] {
                host["collapsed"] = false
                nodes["host:arch"] = .object(host)
            }
            nodes["head"] = ["kind": "header", "title": "Resources", "subtitle": "1 host · needs attention"]
        }
        return nodes
    }

    /// Starts moving the figures, once: each move rereads the open pages and the nav entry.
    static func startTicking() {
        guard on, tick > 0, !ticking else { return }
        ticking = true
        Task { @MainActor in
            while true {
                try? await Task.sleep(nanoseconds: UInt64(tick * 1e9))
                step += 1
                MockSocket.uiOwner?.refreshUi()
            }
        }
    }

    /// The page as it stands at this step.
    static func page() -> MockSocket.MockPage {
        MockSocket.MockPage(title: "Resources", root: "top", nodes: moved(base, step))
    }

    /// The nav entry: the busiest host's CPU, `ask` while a host has a warning; none before a sample.
    static func contribution() -> JSON {
        var nav = parse(MockResourcesFixture.nav).object ?? [:]
        nav["plugin"] = "resources"
        // Before a sample there is no status; before a move, the fixture's.
        if variant == "measuring" { nav["status"] = nil }
        guard step > 0, variant != "measuring" else { return .object(nav) }
        let nodes = moved(base, step)
        let gauges = nodes.filter { $0.key.hasPrefix("g:") && $0.key.hasSuffix(":cpu") }.map(\.value)
        if let busiest = gauges.max(by: { ($0["value"].number ?? 0) < ($1["value"].number ?? 0) }), let text = busiest["text"].string {
            let warned = nodes.keys.contains { $0.hasPrefix("warn:") }
            nav["status"] = warned ? ["text": .string(text), "tone": "ask"] : ["text": .string(text)]
        } else {
            nav["status"] = nil
        }
        return .object(nav)
    }

    /// The Overview's strip row of every measured host and its notices for the warnings, first.
    static func overview(_ nodes: inout [String: JSON]) {
        let page = moved(base, step)
        let route: JSON = ["navigate": ["plugin_page": ["plugin": "resources", "page": "resources"]]]
        var spans: [JSON] = []
        for host in page["hosts"]?["children"].array?.compactMap(\.string) ?? [] {
            let name = String(host.dropFirst("host:".count))
            let parts = [("cpu", "CPU"), ("mem", "RAM"), ("disk", "Disk")].compactMap { kind, label -> String? in
                guard let text = page["g:\(name):\(kind)"]?["text"].string else { return nil }
                return "\(label) \(text)"
            }
            guard !parts.isEmpty else { continue }
            let warned = page.keys.contains { $0.hasPrefix("warn:\(name):") }
            spans.append(["text": .string(name), "faint": true])
            spans.append(warned ? ["text": .string(parts.joined(separator: " · ")), "tone": "ask"] : ["text": .string(parts.joined(separator: " · "))])
        }
        if !spans.isEmpty {
            nodes["strip:resources"] = ["kind": "row", "kicker": "Hosts", "label": "Hosts", "spans": .array(spans), "on": route]
            if case .object(var strip) = nodes["strip"], var children = strip["children"]?.array {
                children.insert("strip:resources", at: min(2, children.count))
                strip["children"] = .array(children)
                nodes["strip"] = .object(strip)
            }
        }
        var notices: [JSON] = []
        for key in page["notices"]?["children"].array?.compactMap(\.string) ?? [] {
            guard let warning = page[key] else { continue }
            let id = "notice:resources:" + String(key.dropFirst("warn:".count))
            nodes[id] = ["kind": "notice", "kicker": warning["kicker"], "text": warning["text"], "tone": "ask", "on": route]
            notices.append(.string(id))
        }
        if !notices.isEmpty, case .object(var list) = nodes["notices"] {
            list["children"] = .array(notices + (list["children"]?.array ?? []))
            nodes["notices"] = .object(list)
        }
    }

    // MARK: Moving figures

    /// A small step, the same for a key at a step: from -1 to 1.
    private static func wobble(_ key: String, _ step: Int) -> Double {
        var hash: UInt64 = 0xcbf2_9ce4_8422_2325
        for byte in "\(key)#\(step)".utf8 {
            hash ^= UInt64(byte)
            hash = hash &* 0x0100_0000_01b3
        }
        return Double(hash % 2001) / 1000 - 1
    }

    private static func percent(_ value: Double) -> String { "\(Int((value * 100).rounded()))%" }

    /// The nodes after `step` moves: percent meters drift, each host's CPU
    /// sparkline gains the CPU's new point, bars and percent cells wobble.
    static func moved(_ nodes: [String: JSON], _ step: Int) -> [String: JSON] {
        guard step > 0 else { return nodes }
        var out = nodes
        for (key, node) in nodes {
            guard case .object(var fields) = node else { continue }
            switch node["kind"].string {
            case "meter" where node["text"].string?.hasSuffix("%") == true && !key.hasPrefix("m:") && !key.contains(":disk"):
                // The gauge drifts; its host's CPU meter follows it.
                let value = min(max((node["value"].number ?? 0) + 0.04 * wobble(key, step), 0), 1)
                fields["value"] = .number(value)
                fields["text"] = .string(percent(value))
                out[key] = .object(fields)
                let full = "m:" + String(key.dropFirst("g:".count))
                if case .object(var meter) = nodes[full] {
                    meter["value"] = .number(value)
                    if meter["text"]?.string?.hasSuffix("%") == true { meter["text"] = .string(percent(value)) }
                    out[full] = .object(meter)
                }
            case "sparkline" where node["style"] == "bars":
                fields["points"] = .array((node["points"].array ?? []).enumerated().map { index, point in
                    point.number.map { .number(min(max($0 + 12 * wobble("\(key)/\(index)", step), 0), 100).rounded()) } ?? .null
                })
                out[key] = .object(fields)
            case "sparkline":
                // Every move is a new newest point: the oldest leaves.
                var points = node["points"].array ?? []
                let last = points.last(where: { $0.number != nil })?.number ?? 0
                let top = node["max"].number ?? (points.compactMap(\.number).max() ?? 1)
                for at in 0..<min(step, points.count) {
                    let point = min(max(last + top * 0.05 * wobble(key, at + 1), 0), top)
                    points.removeFirst()
                    points.append(.number((point * 10).rounded() / 10))
                }
                fields["points"] = .array(points)
                out[key] = .object(fields)
            case "table":
                fields["rows"] = .array((node["rows"].array ?? []).enumerated().map { index, row in
                    guard case .object(var row) = row else { return row }
                    row["cells"] = .array((row["cells"]?.array ?? []).map { cell in
                        guard let text = cell.string, text.hasSuffix("%"), let figure = Double(text.dropLast()) else { return cell }
                        return .string("\(Int(max(figure + 3 * wobble("\(key)/\(index)", step), 0).rounded()))%")
                    })
                    return .object(row)
                })
                out[key] = .object(fields)
            default:
                break
            }
        }
        // A host's CPU history ends on its CPU now, and says it.
        for (key, gauge) in out where key.hasPrefix("g:") && key.hasSuffix(":cpu") {
            let line = "s:" + String(key.dropFirst("g:".count))
            guard case .object(var fields) = out[line], var points = fields["points"]?.array, !points.isEmpty else { continue }
            points[points.count - 1] = .number(((gauge["value"].number ?? 0) * 1000).rounded() / 10)
            fields["points"] = .array(points)
            fields["text"] = gauge["text"]
            out[line] = .object(fields)
        }
        return out
    }
}

#endif
