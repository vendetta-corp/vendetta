import AVFoundation
import Foundation
import VendettaKit
import UIKit

#if DEBUG

extension MockSocket {
    func handle(_ frame: JSON) {
        if handlePin(frame) || MockDemo.handle(frame, self) { return }
        if MockSharing.shared.handle(frame, self) { return }
        if handleDiffUi(frame) { return }
        if handleForgesUi(frame) { return }
        if handleUi(frame) { return }
        if handleCommand(frame) { return }
        if handleVoiceCall(frame) { return }
        if MockLog.shared.handle(frame, self) { return }
        switch frame["type"].string {
        case "hello":
            let missed = MockPerf.connected()
            if Self.resumes, frame["token"].string == MockServer.token, frame["epoch"] == "mock",
                let cursor = frame["cursor"].string.flatMap(UInt64.init)
            {
                seq = max(seq, cursor)
                Self.welcomes += 1
                let now = snapshot()
                push([
                    "type": "welcome", "epoch": "mock", "seq": .number(Double(seq)), "device": "mock-device",
                    "features": now["features"], "harnesses": Self.harnesses, "list": now["list"],
                ])
                push(uiFrame())
                pushLost()
                // What the app missed while away, as one batch after the welcome.
                if !missed.isEmpty {
                    let events: [JSON] = missed.map { message in
                        seq += 1
                        return ["type": "message", "message": message, "seq": .number(Double(seq))]
                    }
                    push(["type": "events", "seq": .number(Double(seq)), "events": .array(events)])
                }
                return
            }
            if frame["token"].string == MockServer.token, !(worker && MockFleet.refuses) {
                push(snapshot())
                push(uiFrame())
                pushLost()
                ringLater()
                alertLater()
                MockSharing.shared.scheduleLaunchEvents(self)
                MockDemo.run("connect", on: self)
            } else {
                push(["type": "error", "code": "unauthorized", "message": "This device is not paired"])
            }
        case "pair":
            if PairingLink.normalize(frame["code"].string ?? "") == MockServer.code {
                push(["type": "paired", "device": "mock-device", "token": .string(MockServer.token)])
                push(snapshot())
                push(uiFrame())
            } else {
                push(["type": "error", "code": "pairing", "message": "Invalid pairing code"])
            }
        case "upload_start", "upload_chunk", "upload_cancel":
            Self.uploads.handle(frame, self)
        case "push_token", "live":
            Self.tokens.append((worker, frame))
            push(frame["type"] == "live" ? ["type": "live_registered", "start": true, "activities": 0, "status": true] : ["type": "push_registered"])
        case "send" where frame["page_marks"].array != nil:
            takePageMarks(frame)
        case "send":
            Self.sends.append(frame)
            let client = frame["client_id"]
            if !Self.cutSends.isEmpty {
                let cut = Self.cutSends.removeFirst()
                close()
                // Unheard, it runs nothing; taken, it runs and its answers go nowhere.
                if cut == .unheard { return }
            }
            if let first = client.string.flatMap({ Self.taken[$0] }) {
                push(["type": "sent", "client_id": client, "id": .string(first)])
                return
            }
            if Self.forgets, frame["ago_ms"].number != nil {
                push(["type": "send_failed", "client_id": client, "unsure": true, "message": "It may have arrived. Check the chat before you send it again."])
                return
            }
            Self.lost.removeAll { $0["client_id"] == client }
            let id = next()
            let topic = frame["topic"]
            if let missing = (frame["attachments"].array ?? []).first(where: { $0["upload"].string.map { !Self.uploads.complete($0) } ?? false }) {
                push(["type": "send_failed", "client_id": client, "message": .string("The upload \(missing["upload"].string ?? "") isn't complete.")])
                return
            }
            if let chat = topic.string, Self.sandboxes[chat]?["state"] == "stopped" {
                // Refused before anything reached the sandbox.
                push(["type": "send_failed", "client_id": client, "reason": "sandbox_stopped", "message": .string(Self.sandboxStopped)])
                return
            }
            if refusesWhileStarting(frame) { return }
            if let refused = MockSharing.shared.refusal(topic.string) {
                // The sharer's worker refused it: nothing reached the agent.
                push(["type": "send_failed", "client_id": client, "reason": .string(refused.reason), "message": .string(refused.message)])
                return
            }
            // A reply to a Progress item names one the chat's plan still holds.
            var progressItem: JSON?
            if !frame["progress_item"].isNull {
                switch Self.progressReply(frame, topic: topic.string) {
                case .success(let item): progressItem = item
                case .failure(let gone):
                    push(["type": "send_failed", "client_id": client, "message": .string(gone.message)])
                    return
                }
            }
            if let chat = topic.string, let text = frame["text"].string, !text.isEmpty { Self.prompts[chat] = text }
            // A marked send: kept for tests to read; a failed transcription
            // refuses it whole, before it is taken.
            let marked = frame["marks"].array != nil
            if marked {
                Self.markedSends.append(frame)
                if Self.failsMarks || ProcessInfo.processInfo.environment["MUX_TRANSCRIBE_FAIL"] != nil,
                    (frame["attachments"].array ?? []).contains(where: { $0["kind"] == "voice" })
                {
                    push(["type": "send_failed", "client_id": client, "message": "A spoken note couldn't be transcribed. Nothing was sent."])
                    return
                }
            }
            // The agent turns a marked send down after it was taken, as after a restart.
            let rejecting = marked && (Self.rejectsMarks || ProcessInfo.processInfo.environment["MUX_REJECT_MARKS"] != nil)
            if let client = client.string { Self.taken[client] = id }
            push(["type": "sent", "client_id": client, "id": .string(id)])
            var message: [String: JSON] = [
                "id": .string(id), "topic": topic, "from": "owner", "ts": now(), "client_id": client,
                "text": frame["text"].isNull ? "" : frame["text"], "format": "plain", "kind": "text",
            ]
            // As the server keeps it: the photos the text names in a references block.
            if let text = frame["text"].string {
                message["text"] = .string(Mention.photoOutgoing(
                    text, mentions: frame["mentions"], attachments: frame["attachments"].array?.count ?? 0))
            }
            if let attachments = frame["attachments"].array, !attachments.isEmpty {
                let blobs: [JSON] = attachments.enumerated().map { index, attachment in
                    Self.blob(of: attachment, id: "b\(id)x\(index)")
                }
                let kind = attachments.first?["kind"].string
                message["kind"] = attachments.count > 1
                    ? "album" : kind == "voice" ? "voice" : kind == "photo" ? "image" : kind == "video" ? "video" : "document"
                message["blobs"] = .array(blobs)
            }
            if let blob = frame["page"].string { message["page"] = Self.page(blob)["title"] }
            if let target = frame["reply_to"].string { message["reply_to"] = .string(target) }
            if let progressItem { message["progress_item"] = progressItem }
            if let marks = frame["marks"].array {
                // As the server keeps it: the marks and the media they are on, never the pictures.
                var spoken: [JSON] = []
                for (index, clip) in (frame["attachments"].array ?? []).enumerated() where clip["kind"] == "voice" {
                    let blob = "b\(id)v\(index)"
                    Self.voiceData[blob] = Data(base64Encoded: clip["data"].string ?? "")
                    var entry: [String: JSON] = ["blob": ["id": .string(blob), "mime": "audio/mp4", "size": 1000, "duration": clip["duration"]]]
                    if let mark = clip["marks"].array?.first { entry["mark"] = mark }
                    spoken.append(.object(entry))
                }
                if !spoken.isEmpty {
                    message["spoken"] = .array(spoken)
                }
                if !spoken.isEmpty, !rejecting {
                    // One edit, once the agent has it, brings every transcript.
                    var heard = message
                    heard["spoken"] = .array(spoken.map { entry in
                        guard case .object(var value) = entry else { return entry }
                        value["transcript"] = .string(value["mark"] == nil ? "Looks good otherwise, thanks." : "Make this part slower.")
                        return .object(value)
                    })
                    heard["outcome"] = "accepted"
                    Task { @MainActor in
                        try? await Task.sleep(nanoseconds: 2_000_000_000)
                        self.event(["type": "edit", "message": .object(heard)])
                    }
                }
                message["kind"] = "text"
                message["blobs"] = nil
                var marked: [JSON] = []
                for mark in marks {
                    guard let blob = mark["blob"].string, let ref = Self.mediaRefs[blob], !marked.contains(ref) else { continue }
                    marked.append(ref)
                }
                message["marks"] = .array(marks)
                message["marked"] = .array(marked)
                Self.keepMarked(frame)
            }
            // As the worker tracks a prompt: waiting, then read, or dropped when
            // its text says so. Photos and slash commands are untracked.
            let words = frame["text"].string ?? ""
            // Marked sends get no receipt, as photos don't.
            let prompt = !marked && !words.hasPrefix("/") && (message["kind"] == "text" || message["kind"] == "voice")
            // As the router: an agent awaiting approval takes no prompt.
            let awaitingApproval = prompt && topic == "t-approval"
            let tracked = prompt && !awaitingApproval
            if tracked { message["receipt"] = "waiting" }
            // As the router: a plain message while the question waits is held
            // until it ends; a reply to its live menu answers it.
            let held = tracked && topic == "t-question" && Self.asked.page != nil && frame["reply_to"].isNull
            // Mid-turn, Claude and omp hold a prompt for the turn's end: waiting until then, or Send now.
            let chat = topic.string ?? ""
            let midTurn = tracked && Self.turnChats.contains(chat) && Self.running.contains(chat) && frame["reply_to"].isNull
            // Held behind the question, or by Claude mid-turn: the owner may still take it back.
            if held || midTurn { message["cancellable"] = true }
            event(["type": "message", "message": .object(message)])
            if Self.holdsDelivery { return }
            if awaitingApproval {
                // Refused, then why, as the server says it: two outcomes.
                let reason = message["kind"] == "voice"
                    ? Self.approvalVoiceRefusal : "The agent is waiting on an approval. Nothing was sent; send it again once it is answered."
                refuse(topic, id, reason)
                return
            }
            event(["type": "delivered", "id": .string(id)])
            if held {
                Self.asked.held.append(.object(message))
                return
            }
            if midTurn {
                Self.midTurn[chat, default: []].append(.object(message))
                return
            }
            if rejecting {
                refuse(topic, id, "The agent restarted before it read this.\nNothing was sent.")
            } else {
                event(["type": "outcome", "topic": topic, "id": .string(id), "outcome": "accepted"])
            }
            if message["kind"] == "voice" {
                // Like the server: the confirmed transcription lands on the voice note.
                message["transcript"] = "Please check why the scheduler retries twice"
                message["same"] = ["owner:Please check why the scheduler retries twice"]
                message["outcome"] = "accepted"
                event(["type": "edit", "message": .object(message)])
            }
            if tracked {
                var settled = message
                settled["outcome"] = "accepted"
                settled["receipt"] = words.lowercased().contains("drop") ? "dropped" : "read"
                Task { @MainActor in
                    try? await Task.sleep(nanoseconds: 1_500_000_000)
                    self.event(["type": "edit", "message": .object(settled)])
                }
            }
            if topic == "t-question", let menu = frame["reply_to"].string, menu == Self.liveMenu {
                if answerText(frame["text"].string ?? "", menu: menu) {
                    Self.asked.record(message: .object(message))
                } else {
                    push(["type": "toast", "text": "Question view changed. Use the latest question buttons."])
                }
                return
            }
            if topic == "t-dialog", let menu = frame["reply_to"].string {
                if !replyDialog(frame["text"].string ?? "", menu: menu) {
                    push(["type": "toast", "text": "Question view changed. Use the latest question buttons."])
                }
                return
            }
            if topic == "t-coach" {
                coach(after: frame["text"].string ?? "")
                return
            }
            let command = (frame["text"].string ?? "").split(separator: " ", maxSplits: 1).map(String.init)
            if let chat = topic.string, command.count == 2, ["/model", "/effort"].contains(command[0]) {
                switchChoice(chat, model: command[0] == "/model" ? command[1] : nil, effort: command[0] == "/effort" ? command[1] : nil)
                return
            }
            if let chat = topic.string, ["/mute", "/unmute"].contains(frame["text"].string ?? "") {
                // As the router: the chat's topic event, then a notice.
                let muted = frame["text"] == "/mute"
                if muted { Self.muted.insert(chat) } else { Self.muted.remove(chat) }
                if let changed = snapshot()["topics"].array?.first(where: { $0["id"].string == chat }) {
                    event(["type": "topic", "topic": changed])
                }
                event(["type": "message", "message": [
                    "id": .string(next()), "topic": topic, "from": "agent", "ts": now(), "kind": "text", "format": "plain",
                    "text": .string(muted ? "Muted: this agent notifies no one but for its alerts." : "Unmuted."),
                ]])
                return
            }
            // A test plays this chat's agent itself.
            if let chat = topic.string, Self.scriptedAgents.contains(chat) { return }
            if Self.turnChats.contains(chat), !words.hasPrefix("/") {
                playTurn(chat, prompt: words)
                return
            }
            let text = frame["text"].string ?? "voice"
            // Router commands answer with notices, like the real server.
            let reply: (text: String, format: String) =
                switch text {
                case "/read" where topic.string.flatMap(Self.startingTerminal) != nil:
                    (topic.string.flatMap(Self.startingTerminal) ?? "", "plain")
                case "/read":
                    ("Terminal snapshot (untrusted; read-only, not a completed assistant reply):\n$ swift test\nBuilding for debugging...\n[12/12] Testing SchedulerTests\nTest Suite 'All tests' passed.", "plain")
                default: ("Got it: **\(text)**", "markdown")
                }
            event(["type": "message", "message": [
                "id": .string(next()), "topic": topic, "from": "agent", "ts": now(), "kind": "text",
                "format": .string(reply.format), "text": .string(reply.text),
            ]])
        case "press":
            Self.presses.append(frame)
            if frame["data"] == "n:now" {
                sendNow(frame)
            } else if frame["data"] == "n:cancel" {
                cancelWaiting(frame)
            } else if pressDialog(frame["data"].string ?? "") {
            } else if pressApproval(frame["data"].string ?? "") || pressSecret(frame["data"].string ?? "", vault: frame["vault"].string, value: frame["value"].string) {
            } else if !pressExtra(frame["data"].string ?? "", on: frame["message"].string ?? "") {
                press(frame["data"].string ?? "", on: frame["message"].string ?? "")
            }
        case "media":
            // Videos stream from MUX_MEDIA, an http server with the test videos.
            let blob = frame["blob"].string ?? ""
            let request = frame["request"]
            server?.ask(blob)
            if blob == "m-vid-gone" {
                push(["type": "media_result", "request": request, "ok": false, "gone": true, "message": "This video is no longer kept"])
            } else if let file = Self.uploads.file(blob) {
                // An upload the owner sent, from where the mock kept it.
                push([
                    "type": "media_result", "request": request, "ok": true, "url": .string(file.absoluteString),
                    "expires_ms": .number(Date().timeIntervalSince1970 * 1000 + 3_600_000),
                ])
            } else if let base = Self.mediaURL ?? ProcessInfo.processInfo.environment["MUX_MEDIA"], let file = Self.videoFiles[blob] {
                Self.mediaRequests += 1
                push([
                    "type": "media_result", "request": request, "ok": true,
                    "url": .string(Self.mediaURL ?? (base.hasPrefix("file:") ? "\(base)/\(file)" : "\(base)/\(file)?grant=\(Self.mediaRequests)")),
                    "expires_ms": .number(Date().timeIntervalSince1970 * 1000 + 3_600_000),
                ])
            } else {
                push(["type": "media_result", "request": request, "ok": false, "message": "No such video"])
            }
        case "fetch" where (frame["blob"].string ?? "").hasPrefix("logo-png-"):
            let blob = frame["blob"].string ?? ""
            Self.logoFetches += 1
            if let data = MockLogos.png[String(blob.dropFirst("logo-png-".count))] {
                push(["type": "blob", "blob": .string(blob), "mime": "image/png", "data": .string(data)])
            } else {
                push(["type": "error", "id": frame["request"], "message": "No such blob"])
            }
        case "fetch" where MockApps.name(ofBlob: frame["blob"].string ?? "") != nil:
            push(MockApps.fetch(frame["blob"].string ?? "") ?? .null)
        case "fetch" where (frame["blob"].string ?? "").hasPrefix("page-training"):
            push(["type": "blob", "blob": frame["blob"], "mime": "text/html", "data": .string(Data(Self.trainingPage.utf8).base64EncodedString())])
        case "fetch" where (frame["blob"].string ?? "").hasPrefix("page-rest"):
            push(["type": "blob", "blob": frame["blob"], "mime": "text/html", "data": .string(Data(Self.restPage.utf8).base64EncodedString())])
        case "fetch" where (frame["blob"].string ?? "").hasPrefix("page"):
            // A small interactive page, like the vendetta-pages skill writes.
            let html = """
                <!doctype html><html><head><meta name="viewport" content="width=device-width,initial-scale=1">
                <style>:root{--bg:#fff;--fg:#1c1c1e;--card:#f4f4f6;--accent:#0a84ff}
                @media (prefers-color-scheme:dark){:root{--bg:#000;--fg:#f2f2f7;--card:#1c1c1e}}
                body{margin:0;padding:16px;background:var(--bg);color:var(--fg);font:16px -apple-system,system-ui}
                .tabs button{min-height:44px;padding:0 14px;border:0;border-radius:10px;margin-right:6px;background:var(--card);color:var(--fg)}
                .tabs button.on{background:var(--accent);color:#fff}.card{background:var(--card);border-radius:14px;padding:14px;margin-top:12px}</style></head>
                <body><h2 style="margin:0">Retry race</h2><p style="opacity:.6;margin:4px 0 0">Why the scheduler retries twice</p>
                <div class="tabs" style="margin-top:12px"><button class="on">Before</button><button>After</button></div>
                <div class="card"><svg viewBox="0 0 300 90" width="100%"><rect x="10" y="20" width="110" height="44" rx="8" fill="#0a84ff"/>
                <text x="65" y="47" fill="#fff" text-anchor="middle" font-size="14">Worker</text><rect x="180" y="20" width="110" height="44" rx="8" fill="#ff9f0a"/>
                <text x="235" y="47" fill="#fff" text-anchor="middle" font-size="14">Lease</text><line x1="120" y1="42" x2="180" y2="42" stroke="currentColor" stroke-width="2"/></svg></div>
                <button style="margin-top:12px;min-height:44px;border:0;border-radius:10px;padding:0 16px;background:var(--accent);color:#fff">Reply: ship the fix</button>
                </body></html>
                """
            push(["type": "blob", "blob": frame["blob"], "mime": "text/html", "data": .string(Data(html.utf8).base64EncodedString())])
        case "fetch" where Self.voiceData[frame["blob"].string ?? ""] != nil:
            let blob = frame["blob"].string ?? ""
            push(["type": "blob", "blob": .string(blob), "mime": "audio/mp4", "data": .string(Self.voiceData[blob]!.base64EncodedString())])
        case "fetch":
            let blob = frame["blob"].string ?? ""
            if Self.picturesWithheld, blob.hasPrefix("gen-") {
                push(["type": "error", "code": "request", "request": "fetch", "id": frame["request"], "message": "The attachment is no longer available"])
                return
            }
            if let picture = Self.pictureData[blob] {
                push(["type": "blob", "blob": .string(blob), "mime": "image/jpeg", "data": .string(picture.base64EncodedString())])
                return
            }
            if let picture = Self.drawnData[blob] {
                push(["type": "blob", "blob": .string(blob), "mime": "image/png", "data": .string(picture.base64EncodedString())])
                return
            }
            // The media chat's photos: smaller, each its own, so marks on them read.
            if blob.hasPrefix("m-img") {
                push(["type": "blob", "blob": .string(blob), "mime": "image/png", "data": .string(Self.mediaPhoto(blob).base64EncodedString())])
                return
            }
            // Larger than the screen, like a phone photo, with a marker to judge the fit.
            let size = CGSize(width: 3000, height: 2000)
            let format = UIGraphicsImageRendererFormat()
            format.scale = 1
            let png = UIGraphicsImageRenderer(size: size, format: format).pngData { context in
                UIColor.systemTeal.setFill()
                context.fill(CGRect(origin: .zero, size: size))
                UIColor.white.setFill()
                context.cgContext.fillEllipse(in: CGRect(x: 1000, y: 500, width: 1000, height: 1000))
            }
            push(["type": "blob", "blob": .string(blob), "mime": "image/png", "data": .string(png.base64EncodedString())])
        case "page" where ["open", "watch", "unwatch"].contains(frame["action"].string ?? ""):
            // open, watch, and unwatch (MockApps).
            push(MockApps.page(frame) ?? ["type": "page_result", "request": frame["request"], "ok": false, "message": "That page is no longer available"])
        case "page":
            // As the server: pins answer with the chat's topic event; state lives beside the page.
            let args = frame["args"]
            let info = Self.page(args["blob"].string ?? "")
            // The apps' pages (MockApps) by their own blobs; the chats' pages by theirs.
            let name = MockApps.name(ofBlob: args["blob"].string ?? "") ?? info["page"].string ?? ""
            if MockApps.name(ofBlob: args["blob"].string ?? "") != nil { MockApps.seed() }
            var reply: [String: JSON] = ["type": "page_result", "request": frame["request"], "ok": true]
            var changed: String?
            switch frame["action"].string {
            case "pin":
                let topic = args["topic"].string ?? ""
                if Self.pins[topic, default: []].count >= 10 {
                    reply = ["type": "page_result", "request": frame["request"], "ok": false, "message": "A chat holds at most ten pins"]
                } else if !Self.pins[topic, default: []].contains(where: { $0["page"].string == name }) {
                    Self.pins[topic, default: []].append(info)
                    changed = topic
                }
            case "unpin":
                let topic = args["topic"].string ?? ""
                Self.pins[topic]?.removeAll { $0["page"] == args["page"] }
                changed = topic
            case "load":
                reply["data"] = Self.pageState[name] ?? .null
            case "save":
                Self.pageState[name] = args["data"]
            default:
                reply = ["type": "page_result", "request": frame["request"], "ok": false, "message": "Unknown page action"]
            }
            push(.object(reply))
            if let changed { event(["type": "topic", "topic": snapshot()["topics"].array?.first { $0["id"].string == changed } ?? .null]) }
        case "timer":
            // As the server: a cancel answers, then the timer's edit says so.
            if frame["id"].string == "timer-rest", Self.timerState == "running" {
                Self.timerState = "cancelled"
                push(["type": "timer_result", "request": frame["request"], "ok": true])
                event(["type": "edit", "message": Self.restTimer()])
            } else {
                push(["type": "timer_result", "request": frame["request"], "ok": false, "message": "That timer has already ended"])
            }
        case "tasks":
            push(MockPlanner.shared.tasks())
        case "task":
            push(MockPlanner.shared.task(frame))
        case "schedule":
            push(MockPlanner.shared.schedule(frame))
        case "agents":
            // A stop or an interrupt runs once by its request, as the plugin's ledger keeps it.
            if ["stop", "interrupt"].contains(frame["action"].string ?? "") {
                Self.stopsAndInterrupts.append(frame)
                if let request = frame["request"].string, let first = Self.answered[request] {
                    push(first)
                    return
                }
                if !Self.cutRequests.isEmpty {
                    let cut = Self.cutRequests.removeFirst()
                    close()
                    if cut == .unheard { return }
                }
                Self.ran.append(frame["request"].string ?? "")
            }
            if Self.unsupported.contains(frame["action"].string ?? "") {
                push(["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": false,
                      "message": "Unsupported agent action"])
                return
            }
            if let refused = MockSharing.shared.agentsRefusal(frame) {
                push(["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": false,
                      "reason": .string(refused.reason), "message": .string(refused.message)])
                return
            }
            // Whole milliseconds, as the server sends them.
            let now = (Date().timeIntervalSince1970 * 1000).rounded()
            let value: JSON
            var renamed: JSON?
            switch frame["action"].string {
            case "history":
                Self.historyReads += 1
                value = Self.tagged(frame["args"], ["entries": .array(Self.history(now: now))])
            case "conversation":
                value = Self.linkedChat(
                    frame["args"]["hash"].string ?? "",
                    topics: (snapshot()["topics"].array ?? []).compactMap { $0["id"].string }, entries: Self.history(now: now))
            case "delete":
                // As the server: by chat or by conversation key, refused as the worker refuses.
                let entries = Self.history(now: now)
                let topic = frame["args"]["topic"].string
                let key = topic.map(Self.conversationKey) ?? frame["args"]["conversation_key"].string ?? ""
                let entry = entries.first { $0["conversation_key"].string == key || (topic != nil && $0["topic"].string == topic) }
                let chat = topic ?? entry?["topic"].string
                let state = chat.flatMap { id in snapshot()["topics"].array?.first { $0["id"].string == id } }?["state"].string
                    ?? entry?["state"].string
                // Its computer is off: only that computer knows whether it may go.
                let off = topic.flatMap { id in
                    MockFleet.on && !MockFleet.vmLinked && MockFleet.worker(of: ["id": .string(id)])["name"] == "vm" ? id : nil
                }
                if let off, frame["args"]["waits"].bool == true {
                    push(["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": true,
                          "value": ["conversation_key": .string(key), "waits": true, "computer": "vm"]])
                    setDeletion(off, ["state": "waits", "computer": "vm"])
                    return
                }
                let refusal: String? =
                    if chat == "t-master" { "The Master is never deleted; stop it instead" }
                    else if entry == nil && (chat.map { id in snapshot()["topics"].array?.contains { $0["id"].string == id } != true } ?? true) {
                        "Unknown agent \(key)"
                    }
                    else if Self.kept.contains(key) { "It is kept; stop keeping it first" }
                    else if chat.map({ !(Self.teams[$0] ?? []).isEmpty }) == true {
                        "It manages a team that still has members; delete or release them first"
                    }
                    else if chat.map({ Self.starts[$0] == nil }) != false,
                        ["running", "question", "approval", "starting"].contains(state ?? "")
                    {
                        "It is working, asking, or waiting on an approval; wait for it, or interrupt it first"
                    }
                    else { nil }
                if let refusal {
                    push(["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": false,
                          "message": .string("\(refusal). Nothing was deleted.")])
                    return
                }
                if let id = entry?["id"].string { MockSocket.deleted.insert(id) }
                if let chat {
                    Self.deletedTopics.insert(chat)
                    Self.endStart(chat)
                    for (manager, members) in Self.teams { Self.teams[manager] = members.filter { $0 != chat } }
                    event(["type": "topic_deleted", "topic": .string(chat)])
                }
                var gone: [String: JSON] = ["conversation_key": .string(key)]
                if let why = Self.continues[topic ?? key] { gone["continues"] = .string(why) }
                value = .object(gone)
            case "take_back_deletion":
                let topic = frame["args"]["topic"].string ?? ""
                push(["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": true,
                      "value": ["conversation_key": .string(Self.conversationKey(topic))]])
                setDeletion(topic, nil)
                return
            case "create", "assign", "release", "managers":
                team(frame)
                return
            case "retry":
                retryStart(frame)
                return
            case "team_choices", "set_team_choice":
                teamChoice(frame)
                return
            case "set_choice":
                agentChoice(frame)
                return
            case "projects":
                // MUX_PROJECTS_FAIL=N refuses the first N reads.
                Self.projectReads += 1
                if Self.projectReads <= Self.projectsFailing {
                    push(["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": false,
                          "message": "Vendetta couldn't read the projects."])
                    return
                }
                // Every record, most recently used first. A fresh Vendetta with no
                // project yet (`-UITestNoProjects` or MUX_NO_PROJECTS) lists only Chats.
                let fresh = ProcessInfo.processInfo.arguments.contains("-UITestNoProjects")
                    || ProcessInfo.processInfo.environment["MUX_NO_PROJECTS"] != nil
                let all = Self.projectChoices["projects"].array ?? []
                value = Self.tagged(frame["args"], ["projects": .array(fresh ? Array(all.prefix(1)) : all)])
            case "project_set":
                let set = projectSet(frame["args"])
                guard set.ok else {
                    push(["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": false,
                          "message": .string(set.message ?? "Refused")])
                    return
                }
                if let renamed = set.renamed {
                    Self.projectColors[renamed.to] = Self.projectColors[renamed.from]
                    if let group = (snapshot()["groups"].array ?? []).first(where: { $0["name"].string == renamed.from }),
                        let id = group["id"].string
                    {
                        Self.groupNames[id] = renamed.to
                    }
                }
                if let color = frame["args"]["color"].int,
                    let name = Self.records.first(where: { $0.id == frame["args"]["id"].string })?.name
                {
                    Self.projectColors[name] = UInt32(color)
                }
                push(["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": true, "value": [:]])
                event(["type": "projects"])
                for group in snapshot()["groups"].array ?? [] where set.renamed.map({ group["name"].string == $0.to }) == true {
                    event(["type": "group", "group": group])
                }
                return
            case "options":
                value = Self.launchOptions
            case "info":
                // As an agent's records read: model, context, session, and limits.
                let topic = frame["args"]["topic"].string ?? ""
                if let left = Self.unanswered[topic], left > 0 {
                    Self.unanswered[topic] = left - 1
                    return
                }
                if let left = Self.unbound[topic], left > 0 {
                    Self.unbound[topic] = left - 1
                    push(["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": false,
                          "message": "That chat has no conversation"])
                    return
                }
                let provider = Self.provider(topic), codex = provider == "codex"
                let soon = (now + 8_040_000)
                let choice = Self.agentChoices[topic] ?? (name: codex ? "GPT-5.5" : "Opus 5.5", effort: "xhigh")
                // `MUX_USAGE_FULL=1`: its context and week are nearly spent.
                let full = ProcessInfo.processInfo.environment["MUX_USAGE_FULL"] != nil
                var info: [String: JSON] = [
                    "provider": .string(provider), "supported": true, "as_of_ms": .number(now - 60_000),
                    "model": ["id": .string(codex ? "gpt-5.5" : "claude-opus-5-5"), "name": .string(choice.name), "effort": .string(choice.effort),
                              "detail": "thinking summarized"],
                    "context": ["used": .number(full ? 962_400 : 713_695), "window": 1_000_000],
                    "session": ["input": 12_000, "output": 340_000, "cache_read": 51_000_000, "cache_write": 900_000,
                                "reasoning": 120_000, "responses": 3848],
                    "limits": [
                        ["name": "5-hour", "used_percent": 42, "window_minutes": 300, "resets_at_ms": .number(soon),
                         "as_of_ms": .number(now - 300_000)],
                        ["name": "Weekly", "scope": codex ? .null : "Opus", "used_percent": .number(full ? 97 : 88), "window_minutes": 10080,
                         "resets_at_ms": .number(now + 3 * 86_400_000), "as_of_ms": .number(now - 300_000)],
                    ],
                    "plan": .string(codex ? "pro" : "max 20x"),
                ]
                if let logins = Self.createdLogins[topic] { info["logins"] = logins }
                value = .object(info)
            case "avatar":
                // As the server: the chat's picture follows the answer as its topic event.
                let topic = frame["args"]["topic"].string ?? ""
                if let emoji = frame["args"]["emoji"].string {
                    Self.pictures[topic] = ["emoji": .string(emoji)]
                } else if let image = frame["args"]["image"].string, let data = Data(base64Encoded: image) {
                    let id = "avatar-" + SHA256Hex.of(data)
                    Self.pictureData[id] = data
                    Self.pictures[topic] = ["image": .string(id)]
                } else {
                    Self.pictures[topic] = nil
                    Self.ownerRemoved.insert(topic)
                }
                value = [:]
                renamed = snapshot()["topics"].array?.first { $0["id"].string == topic }
            case "commands":
                // As a Claude agent's live list, with Vendetta's own.
                func command(_ name: String, _ description: String, _ hint: String? = nil, _ source: String = "builtin") -> JSON {
                    ["name": .string(name), "description": .string(description), "hint": hint.map(JSON.string) ?? .null,
                     "source": .string(source)]
                }
                value = ["live": true, "commands": [
                    command("add-dir", "Add a new working directory", "<path>"),
                    command("compact", "Free up context by summarizing the conversation so far",
                            "<optional custom summarization instructions>"),
                    command("context", "Visualize current context usage as a colored grid"),
                    command("init", "Initialize a new CLAUDE.md file with codebase documentation"),
                    command("pr-comments", "Get comments from a GitHub pull request"),
                    command("rename", "Rename the current conversation", "[name]"),
                    command("review", "Review a pull request"),
                    command("security-review", "Complete a security review of the pending changes on the current branch"),
                    command("frontend-design", "Create distinctive, production-grade frontend interfaces", nil, "skill"),
                    command("marketing-skills:copywriting", "Write or improve marketing copy for any page", nil, "plugin"),
                    command("gateway:search", "Search the homelab gateway's tools", "<query>", "mcp"),
                    command("queue", "Queue a prompt to send after this turn", "<prompt>", "vendetta"),
                    command("transcribe", "Transcribe the voice note you reply to", nil, "vendetta"),
                    command("mute", "Stop this agent notifying you, but for its alerts", nil, "vendetta"),
                    command("unmute", "Let this agent notify you again", nil, "vendetta"),
                ]]
            case "stop":
                // As the server: the agent exits and its chat says so; nothing is added to it.
                // The stubborn one runs on, stopping, until Force stop.
                let topic = frame["args"]["topic"].string ?? ""
                if topic == Self.stubborn, !Self.stopped.contains(topic) {
                    // MUX_STOPPING_LEAD_MS stamps the Stop that much later, so a slow isim run still sees it stopping.
                    let lead = Double(ProcessInfo.processInfo.environment["MUX_STOPPING_LEAD_MS"] ?? "") ?? 0
                    if Self.stoppingSince[topic] == nil { Self.stoppingSince[topic] = (Date().timeIntervalSince1970 * 1000 + lead).rounded() }
                    value = ["stopping": true]
                } else {
                    Self.stopped.insert(topic)
                    value = [:]
                }
                renamed = snapshot()["topics"].array?.first { $0["id"].string == topic }
            case "force_stop":
                // As the server: only the process a Stop reached is ended, and the chat then shows it exited.
                let topic = frame["args"]["topic"].string ?? ""
                guard Self.stoppingSince.removeValue(forKey: topic) != nil else {
                    push(["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": false,
                          "message": "This chat's agent isn't the one Stop reached. Nothing was force stopped."])
                    return
                }
                Self.stopped.insert(topic)
                value = [:]
                renamed = snapshot()["topics"].array?.first { $0["id"].string == topic }
            case "restart":
                // As the server: refused as busy while it works or asks, unless forced; restarted, it
                // runs the newest build, so its chat no longer says it runs an older one.
                let topic = frame["args"]["topic"].string ?? ""
                let state = snapshot()["topics"].array?.first(where: { $0["id"].string == topic })?["state"].string ?? "exited"
                let force = frame["args"]["force"] == true
                let refusal: String? =
                    if state == "exited" { "It is no longer running. Nothing was restarted." }
                    else if !force && ["running", "question", "approval"].contains(state) {
                        "busy: It is working or waiting on a question. Nothing was restarted."
                    }
                    else { nil }
                if let refusal {
                    push(["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": false,
                          "message": .string(refusal)])
                    return
                }
                Self.restarted[topic] = force
                value = ["resending": 0]
                renamed = snapshot()["topics"].array?.first { $0["id"].string == topic }
            case "interrupt":
                // As the server: only a running turn ends, and the chat then shows the agent
                // ready; nothing is added to it, and its newest message is marked.
                let topic = frame["args"]["topic"].string ?? ""
                guard snapshot()["topics"].array?.first(where: { $0["id"].string == topic })?["state"] == "running" else {
                    push(["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": false,
                          "message": "The agent isn't working on a turn. Nothing was interrupted."])
                    return
                }
                Self.running.remove(topic)
                Self.interrupted.insert(topic)
                // The chat's newest message is marked for every device.
                if let marked = snapshot()["messages"].array?.first(where: { $0["topic"].string == topic && $0["interrupted"] == true }) {
                    event(["type": "edit", "message": marked])
                }
                value = [:]
                renamed = snapshot()["topics"].array?.first { $0["id"].string == topic }
            case "project_colors":
                value = ["colors": overview()["colors"]]
            case "project_files":
                value = ["files": .array(Self.projectFiles)]
            case "trust_project", "approve_project_item", "start_declared":
                // As the worker: trust and approval take the hash shown, refused with `changed` otherwise.
                if let message = Self.decide(frame["action"].string ?? "", frame["args"]) {
                    push(["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": false,
                          "message": .string(message)])
                    return
                }
                value = [:]
                push(["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": true, "value": value])
                event(["type": "project_files", "files": .array(Self.projectFiles)])
                return
            case "canvas_color":
                // As the worker: any project, live or not, takes another of the 12 colors.
                let project = frame["args"]["project"].string ?? ""
                guard let color = frame["args"]["color"].int, (0...11).contains(color) else {
                    push(["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": false,
                          "message": "canvas_color needs a project and a color from 0 to 11"])
                    return
                }
                // A shared project's apart from the owner's own of that name, as `project@person`.
                let person = frame["args"]["person"].string
                if !project.isEmpty { Self.projectColors[person.map { "\(project)@\($0)" } ?? project] = UInt32(color) }
                value = [:]
            case "mute":
                // As the server: the chat's topic event follows the answer.
                let topic = frame["args"]["topic"].string ?? ""
                let muted = frame["args"]["muted"].bool == true
                if muted { Self.muted.insert(topic) } else { Self.muted.remove(topic) }
                value = ["conversation_key": .string("conv-\(topic)"), "muted": .bool(muted)]
                renamed = snapshot()["topics"].array?.first { $0["id"].string == topic }
            case "team_updates":
                value = ["on": .bool(Self.teamUpdates)]
            case "set_team_updates":
                // As the server: a chat's own setting is always kept; the global one leaves it alone.
                let on = frame["args"]["on"].bool == true
                if let topic = frame["args"]["topic"].string {
                    Self.teamUpdatesOwn[topic] = on
                    value = ["on": .bool(Self.teamUpdatesOn(topic))]
                    renamed = snapshot()["topics"].array?.first { $0["id"].string == topic }
                } else {
                    Self.teamUpdates = on
                    value = ["on": .bool(on)]
                }
            case "snooze", "unsnooze", "settle", "unsettle":
                // As the server: the chat's topic event follows the answer.
                let topic = frame["args"]["topic"].string ?? ""
                switch frame["action"].string ?? "" {
                case "snooze":
                    let until = frame["args"]["until_ms"].number ?? 0
                    Self.snoozed[topic] = until
                    wakeMock(topic, at: until)
                    Self.settledChats.remove(topic)
                case "unsnooze": Self.snoozed[topic] = nil
                case "settle":
                    Self.settledChats.insert(topic)
                    Self.snoozed[topic] = nil
                default: Self.settledChats.remove(topic)
                }
                value = [:]
                renamed = snapshot()["topics"].array?.first { $0["id"].string == topic }
            case "reorder":
                // As the server: the new list comes before the reply, `{}`.
                MockList.reorder(frame["args"]["topics"].array?.compactMap(\.string) ?? [])
                pushList()
                value = [:]
            case "keep":
                // As the server: by chat or by conversation key; a chat's topic event follows the answer.
                let topic = frame["args"]["topic"].string
                let key = topic.map(Self.conversationKey) ?? frame["args"]["conversation_key"].string ?? ""
                let kept = frame["args"]["kept"].bool == true
                if topic == "t-master" {
                    push(["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": false,
                          "message": "The Master is never deleted automatically"])
                    return
                }
                if kept { Self.kept.insert(key) } else { Self.kept.remove(key) }
                // Keeping and ephemeral exclude each other.
                if kept { Self.ephemeral.remove(key) }
                value = ["conversation_key": .string(key), "kept": .bool(kept), "ephemeral": false]
                if let topic { renamed = snapshot()["topics"].array?.first { $0["id"].string == topic } }
            case "ephemeral":
                // As the server: by chat or by conversation key; a chat's topic event follows the answer.
                let topic = frame["args"]["topic"].string
                let key = topic.map(Self.conversationKey) ?? frame["args"]["conversation_key"].string ?? ""
                let ephemeral = frame["args"]["ephemeral"].bool == true
                if topic == "t-master" {
                    push(["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": false,
                          "message": "The Master is never deleted automatically"])
                    return
                }
                if ephemeral {
                    Self.ephemeral.insert(key)
                    Self.kept.remove(key)
                } else {
                    Self.ephemeral.remove(key)
                }
                value = ["conversation_key": .string(key), "ephemeral": .bool(ephemeral)]
                if let topic { renamed = snapshot()["topics"].array?.first { $0["id"].string == topic } }
            case "rename":
                // As the server: the chat's new title follows the answer as its topic event.
                let topic = frame["args"]["topic"].string ?? ""
                let name = frame["args"]["name"].string ?? ""
                Self.names[topic] = name.isEmpty ? nil : name
                value = ["conversation_key": .string("conv-\(topic)"), "name": .string(name)]
                renamed = snapshot()["topics"].array?.first { $0["id"].string == topic }
            default:
                value = ["ok": true]
            }
            push(["type": "agents_result", "request": frame["request"], "action": frame["action"], "ok": true, "value": value])
            if let renamed { event(["type": "topic", "topic": renamed]) }
        case "narrate":
            // MUX_NARRATION names MP3s, separated by colons, for the mock voice
            // service to return as pieces, a second apart, each estimating the
            // whole a little long until the last, as the server does.
            let request = frame["request"]
            let pieces = (ProcessInfo.processInfo.environment["MUX_NARRATION"] ?? "").split(separator: ":")
                .compactMap { FileManager.default.contents(atPath: String($0)) }
            guard !pieces.isEmpty else {
                push(["type": "narration_result", "request": request, "ok": false, "message": "No voice service"])
                return
            }
            let total = pieces.compactMap { try? AVAudioPlayer(data: $0).duration }.reduce(0, +)
            Task {
                for (index, piece) in pieces.enumerated() {
                    try? await Task.sleep(nanoseconds: 1_000_000_000)
                    self.push([
                        "type": "narration_part", "request": request, "index": .number(Double(index)),
                        "mime": "audio/mpeg", "data": .string(piece.base64EncodedString()),
                        "length": .number(index == pieces.count - 1 ? total : total + 2),
                    ])
                }
                self.push(["type": "narration_result", "request": request, "ok": true, "parts": .number(Double(pieces.count))])
            }
        case "queue":
            let topic = frame["topic"].string ?? ""
            var items = MockSocket.queues[topic] ?? []
            switch frame["action"].string {
            case "add":
                MockSocket.queueId += 1
                items.append(["id": .string(String(MockSocket.queueId)), "text": frame["text"]])
            case "remove": items.removeAll { $0["id"] == frame["id"] }
            case "edit":
                if let index = items.firstIndex(where: { $0["id"] == frame["id"] }) {
                    items[index] = ["id": frame["id"], "text": frame["text"]]
                }
            case "move":
                if let index = items.firstIndex(where: { $0["id"] == frame["id"] }) {
                    let item = items.remove(at: index)
                    items.insert(item, at: min(frame["index"].int ?? 0, items.count))
                }
            case "again":
                if let index = items.firstIndex(where: { $0["id"] == frame["id"] }) { items[index]["unconfirmed"] = nil }
            case "clear": items = []
            default: break
            }
            MockSocket.queues[topic] = items
            push(["type": "queue_result", "request": frame["request"], "ok": true])
            event(["type": "queue", "topic": .string(topic), "items": .array(items.map(JSON.object)), "paused": false])
        case "tool_detail":
            push(MockToolDetails.reply(frame))
        case "get_message":
            // As the server: the message as it is now, to this connection alone and without `seq`.
            let id = frame["id"].string ?? ""
            Self.copyRequests.append(id)
            var copy: [String: JSON] = ["type": "message_copy", "topic": frame["topic"], "id": .string(id)]
            if let message = Self.copies[id] { copy["message"] = message }
            push(.object(copy))
        case "older":
            // As the server: up to `limit` held messages ordered before `before`, oldest first.
            Self.olderRequests.append(frame)
            let before = frame["before"].string == "" ? UInt64.max : UInt64(frame["before"].string ?? "") ?? 0
            let limit = frame["limit"].int ?? 50
            if let perf = MockPerf.older(frame["topic"].string ?? "", before: before, limit: limit) {
                push([
                    "type": "older_result", "request": frame["request"], "topic": frame["topic"], "before": frame["before"],
                    "messages": .array(perf.messages), "more": .bool(perf.more),
                ])
                break
            }
            let held = (Self.olderHeld[frame["topic"].string ?? ""] ?? []).filter {
                (UInt64($0["id"].string ?? "") ?? 0) < before
            }
            let answer = {
                self.push([
                    "type": "older_result", "request": frame["request"], "topic": frame["topic"], "before": frame["before"],
                    "messages": .array(Array(held.suffix(limit))), "more": .bool(held.count > limit),
                ])
            }
            if Self.holdsOlder { Self.olderWaiting.append(answer) } else { answer() }
        case "retry_history":
            // As the server: `retrying` at once, then the messages and no `history`, or `failed` again.
            let topic = frame["topic"].string ?? ""
            Self.historyRetries.append(topic)
            guard Self.historyFailed[topic] == "failed" else { break }
            Self.historyFailed[topic] = "retrying"
            if let changed = topicJSON(topic) { event(["type": "topic", "topic": changed]) }
            Task { @MainActor in
                try? await Task.sleep(nanoseconds: Self.historyRetryTakes)
                guard Self.historyFailed[topic] == "retrying" else { return }
                if Self.historyRetryFails {
                    Self.historyFailed[topic] = "failed"
                } else {
                    Self.historyFailed[topic] = nil
                    for message in self.snapshot()["messages"].array ?? [] where message["topic"].string == topic {
                        self.event(["type": "message", "message": message])
                    }
                }
                if let changed = self.topicJSON(topic) { self.event(["type": "topic", "topic": changed]) }
            }
        case "ping":
            push(["type": "pong"])
        case "presence":
            Self.presences.append(frame)
        case "read":
            Self.reads.append(frame)
            MockLog.shared.read(frame)
        default:
            break
        }
    }

    /// `topic`'s deletion as its devices hear of it from here on; nil when there is none.
    func setDeletion(_ topic: String, _ deletion: JSON?) {
        Self.deletions[topic] = deletion
        guard let now = snapshot()["topics"].array?.first(where: { $0["id"].string == topic }) else { return }
        event(["type": "topic", "topic": now])
    }
}

#endif
