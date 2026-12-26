import Foundation
import VendettaKit

#if DEBUG

/// The mock's expandable tool calls (`-UITestToolDetails` or MUX_TOOL_DETAILS), off otherwise so the other
/// fixtures stay as they are: Run's working turn keys its tool lines, as the server does (docs/app-protocol.md,
/// "Tool details"), and `tool_detail` answers from what the mock holds. `kr0` can no longer be read, `kc1` is a finished Bash call with a
/// cut output, `kr1` runs on its first reading and is done on the next, `kg1` failed, `ku1` can no longer be read.
enum MockToolDetails {
    /// Tests turn the mock's tool details on without a launch argument.
    nonisolated(unsafe) static var testing = false
    /// The keys asked for, in order.
    nonisolated(unsafe) static var requests: [String] = []

    static var on: Bool {
        testing || ProcessInfo.processInfo.arguments.contains("-UITestToolDetails")
            || ProcessInfo.processInfo.environment["MUX_TOOL_DETAILS"] != nil
    }

    static let mark = MockLiveDiffs.mark

    /// The turn's responses with keys on their tool lines, and two more calls.
    static func responses(_ responses: [JSON]) -> [JSON] {
        guard on else { return responses }
        return responses.map { response in
            guard let text = response.string else { return response }
            return .string(
                text
                    .replacingOccurrences(
                        of: "⏺ Bash(cargo test -p scheduler -- --test-threads 1)",
                        with: "⏺ Read(Cargo.toml)\(mark)kr0\(mark)\n⏺ Bash(cargo test -p scheduler -- --test-threads 1)\(mark)kc1\(mark)")
                    .replacingOccurrences(
                        of: "⏺ Read(src/scheduler/retry.rs)",
                        with: "⏺ Read(src/scheduler/retry.rs)\(mark)kr1\(mark)\n⏺ Grep(rearm)\(mark)kg1\(mark)\n⏺ Glob(src/**/*.rs)\(mark)ku1\(mark)"))
        }
    }

    /// The server's answer to a `tool_detail`.
    static func reply(_ frame: JSON) -> JSON {
        let key = frame["key"].string ?? ""
        requests.append(key)
        var reply: [String: JSON] = ["type": "tool_detail_result", "request": frame["request"], "topic": frame["topic"], "key": .string(key)]
        switch key {
        case "kc1":
            reply["detail"] = [
                "key": "kc1", "name": "Bash", "status": "ok",
                "input": [["label": "command", "text": "cargo test -p scheduler -- --test-threads 1", "style": "code"]],
                "output": "running 12 tests\ntest lease::rearm ... ok\ntest retry::overlap ... ok\ntest retry::slow_attempt ... ok\n\ntest result: ok. 12 passed; 0 failed",
                "output_truncated": true,
            ]
        case "kr1":
            let running = requests.filter { $0 == "kr1" }.count == 1
            var detail: [String: JSON] = [
                "key": "kr1", "name": "Read", "status": running ? "running" : "ok",
                "input": [["label": "file_path", "text": "src/scheduler/retry.rs", "style": "code", "short": true]],
            ]
            if !running { detail["output"] = "fn retry(lease: &Lease) -> Result<()> {\n    lease.rearm();\n    attempt().await\n}" }
            reply["detail"] = .object(detail)
        case "kg1":
            reply["detail"] = [
                "key": "kg1", "name": "Grep", "status": "failed",
                "input": [
                    ["label": "glob", "text": "*.rs", "style": "code", "short": true],
                    ["label": "path", "text": "src/scheduler", "style": "code", "short": true],
                    ["label": "pattern", "text": "rearm", "style": "code", "short": true],
                ],
                "input_truncated": true,
                "output": "grep: src/scheduler: Permission denied",
            ]
        default: break
        }
        return .object(reply)
    }
}

#endif
