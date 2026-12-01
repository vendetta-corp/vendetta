import Foundation
import VendettaKit

#if DEBUG

// MARK: The MCP gateway, as the worker publishes it

/// The worker's MCP gateway pages (plugin `vendetta`, docs/dev/plugin-ui-tools.md): the
/// Settings page and a tool picker per target, read from a sample the worker's own
/// builder wrote (`web/mock/fixtures/tools/STATE.json`, `src/tools/page.rs` `samples`),
/// so the app draws exactly what the worker sends. A switch flips as the worker's
/// `toggle` would: a server's All switch locks its tools on; Add and Remove answer
/// with the worker's notice.
///
/// Off unless MUX_TOOLS names a sample file, so the other fixtures stay as they are.
final class MockTools: @unchecked Sendable {
    nonisolated(unsafe) static let shared = MockTools()

    static var on: Bool { shared.sample != nil }

    static let plugin = MockProviders.core

    private(set) var sample: JSON?
    /// The pages as they stand, by id: the sample's, with the switches pressed since.
    var pages: [String: JSON] = [:]
    /// The actions answered, newest last: what tests read.
    var calls: [String] = []

    init() {
        guard let path = ProcessInfo.processInfo.environment["MUX_TOOLS"],
              let data = FileManager.default.contents(atPath: path),
              let text = String(data: data, encoding: .utf8),
              let sample = try? JSON.parse(text)
        else { return }
        self.sample = sample
        pages = sample["pages"].object ?? [:]
    }

    var contributions: [JSON] {
        (sample?["contributions"].array ?? []).map { contribution in
            var entry = contribution.object ?? [:]
            entry["plugin"] = .string(Self.plugin)
            return .object(entry)
        }
    }

    func page(_ plugin: String, _ page: String) -> MockSocket.MockPage? {
        guard plugin == Self.plugin, let found = pages[page] else { return nil }
        return MockSocket.MockPage(
            title: found["title"].string ?? "", root: found["root"].string ?? "top", nodes: found["nodes"].object ?? [:])
    }

    /// One of the pages' actions, as the worker answers it.
    func call(plugin: String, page: String?, on: JSON) -> Result<JSON, MockRefusal>? {
        guard plugin == Self.plugin, let page, pages[page] != nil else { return nil }
        let action = on["action"].string ?? ""
        calls.append(action)
        switch action {
        case "toggle":
            let what = on["args"]["what"].string ?? ""
            toggle(page, what)
            return .success([:])
        case "add_server":
            return .success(["notice": "Added. Confirm its token in Settings → Secrets."])
        case "remove_server":
            return .success(["notice": .string("Removed \(on["args"]["name"].string ?? "it").")])
        default:
            return .failure(.init(message: "No such action."))
        }
    }

    /// Flips the switch acting on `what`: a server's All locks its tools on, or lets them go.
    private func toggle(_ page: String, _ what: String) {
        guard var nodes = pages[page]?["nodes"].object else { return }
        guard let (key, node) = nodes.first(where: { $0.value["on"]["args"]["what"].string == what }) else { return }
        let value = !(node["value"].bool ?? false)
        var changed = node.object ?? [:]
        changed["value"] = .bool(value)
        nodes[key] = .object(changed)
        if what.hasPrefix("mcp:") {
            let server = String(what.dropFirst(4))
            let label = server.split(separator: "@").first.map(String.init) ?? server
            for (other, tool) in nodes where tool["on"]["args"]["what"].string?.hasPrefix("tool:\(server)/") == true {
                var row = tool.object ?? [:]
                row["value"] = .bool(value)
                row["locked"] = value ? .bool(true) : nil
                row["status"] = value ? .string("With all of \(label)") : nil
                nodes[other] = .object(row.compactMapValues { $0 })
            }
        }
        var updated = pages[page]?.object ?? [:]
        updated["nodes"] = .object(nodes)
        pages[page] = .object(updated)
    }
}

#endif
