import Foundation
import VendettaKit

#if DEBUG

/// The mock's background jobs: of the chat MUX_BACKGROUND or MUX_JOBS names, or those a test sets.
/// `agent_jobs` answers from them, as docs/app-protocol.md says.
enum MockJobs {
    /// The wire's jobs with what opening each gives, by chat. One `ended` is not listed, and says so opened.
    nonisolated(unsafe) static var testing: [String: [JSON]] = [:]
    /// The harness has no words for them.
    nonisolated(unsafe) static var untold = false
    /// A server without the request refuses it.
    nonisolated(unsafe) static var refused = false
    /// The jobs asked for, in order; empty for the list.
    nonisolated(unsafe) static var requests: [String] = []

    static func reset() { (testing, untold, refused, requests) = ([:], false, false, []) }

    private static func jobs(_ topic: String) -> [JSON] {
        if let set = testing[topic] { return set }
        let env = ProcessInfo.processInfo.environment
        return topic == env["MUX_BACKGROUND"] || topic == env["MUX_JOBS"] ? demo : []
    }

    /// Its count leaves out the subagents the chat lists.
    static func count(_ topic: String) -> Int {
        let listed = MockSocket.subagents[topic] != nil
        return jobs(topic).filter { $0["ended"] != true && !(listed && $0["kind"] == "subagent") }.count
    }

    static func asked(_ frame: JSON, _ push: (JSON) -> Void) {
        requests.append(frame["job"].string ?? "")
        if refused {
            return push(["type": "error", "code": "request", "request": "agent_jobs", "id": frame["request"], "message": "Unsupported request"])
        }
        let jobs = jobs(frame["topic"].string ?? "")
        let rows = jobs.filter { $0["ended"] != true }.map { job in
            JSON.object((job.object ?? [:]).filter { (untold ? ["id", "kind"] : ["id", "kind", "title", "started_ms"]).contains($0.key) })
        }
        var reply: [String: JSON] = ["jobs": .array(rows)]
        if untold { reply["untold"] = true }
        if !untold, let id = frame["job"].string, let job = jobs.first(where: { $0["id"].string == id }) {
            reply["open"] = .object((job.object ?? [:]).filter { !["kind", "title", "started_ms"].contains($0.key) })
        }
        push(["type": "agent_jobs_result", "request": frame["request"], "topic": frame["topic"], "jobs": .object(reply)])
    }

    private static let start = Date().timeIntervalSince1970

    /// A test run whose output grows while it is read, a watcher, and a server.
    private static var demo: [JSON] {
        func began(_ minutes: Double) -> JSON { .number(((start - minutes * 60) * 1000).rounded()) }
        let suites = ["cart", "checkout", "coupons", "login", "orders", "search", "shipping", "stock"]
        let ran = min(184, 26 + Int((Date().timeIntervalSince1970 - start) / 2))
        let lines = (0..<ran).map { "  ✓ \($0 + 1) \(suites[$0 % suites.count]).spec.ts (\(1 + $0 % 3).\($0 * 7 % 10)s)" }
        return [
            [
                "id": "b1f4c2", "kind": "command", "title": "Run the browser tests", "started_ms": began(3.3),
                "command": "cd web && bun run build && \\\n  bun run e2e -- --workers 4",
                "output": .string((["Running 184 tests using 4 workers", ""] + lines).joined(separator: "\n")),
            ],
            [
                "id": "b30e55", "kind": "watcher", "title": "Watch the build log for errors", "started_ms": began(9),
                "command": "tail -F build.log | grep --line-buffered error", "output": "",
            ],
            [
                "id": "b7a90d", "kind": "server", "title": "Start the preview server", "started_ms": began(41),
                "command": "bun run dev --port 5173", "output": "  VITE v7.3.0  ready in 412 ms\n",
            ],
        ]
    }
}

#endif
