import Foundation
import MuxscopeKit

/// Terminal snapshots asked of an agent, shown in a sheet and kept out of
/// the chat.
extension AppModel {
    // MARK: Inspection

    /// A look at an agent's terminal (`/read`), whose reply the app shows in a sheet.
    struct Inspection: Identifiable, Equatable {
        /// One sheet per agent; a refresh keeps it open.
        var id: String { "terminal-\(topic ?? "")" }
        /// This request, to ignore timeouts of earlier ones.
        let token = UUID()
        let topic: String?
        var clientId = UUID().uuidString
        /// The server ID of the command; its reply follows it.
        var command: UInt64?
        var reply: Message?
        var failed: String?
    }

    static let terminalPrefix = "Terminal snapshot"
    static let inspectionTimeout: UInt64 = 15_000_000_000

    /// Reads the agent's terminal, its reply shown in a sheet.
    func inspect(topic: String?) {
        let request = Inspection(topic: topic)
        inspection = request
        // The request and its reply belong to the sheet, never the chat.
        suppressed.insert(request.clientId)
        let frame: JSON = [
            "type": "send", "client_id": .string(request.clientId), "topic": topic.map(JSON.string) ?? .null,
            "text": "/read",
        ]
        let task = send(frame)
        Task { [weak self] in
            if await task.value == false {
                self?.inspectionFailed(request.token, "Offline")
                return
            }
            try? await Task.sleep(nanoseconds: Self.inspectionTimeout)
            self?.inspectionFailed(request.token, "No reply from Muxscope")
        }
    }

    private func inspectionFailed(_ token: UUID, _ message: String) {
        guard inspection?.token == token, inspection?.reply == nil else { return }
        inspection?.failed = message
    }

    /// Captures the router's reply to a pending inspection.
    func observeInspection(_ frame: JSON) {
        guard var request = inspection, request.reply == nil, request.failed == nil else { return }
        switch frame["type"].string {
        case "sent" where frame["client_id"].string == request.clientId:
            request.command = frame["id"].id.flatMap(UInt64.init)
        case "send_failed" where frame["client_id"].string == request.clientId:
            request.failed = frame["message"].string ?? "Not sent"
        case "message":
            guard let command = request.command, let message = Message(json: frame["message"]),
                message.from == .agent, message.topic == request.topic, message.numericId > command,
                !message.isBlank
            else { return }
            // Only the exact snapshot reply; anything else stays an ordinary message.
            guard message.text.hasPrefix(Self.terminalPrefix) else { return }
            suppressed.insert(message.id)
            request.reply = message
        default:
            return
        }
        inspection = request
    }
}
