import Foundation
import VendettaKit

extension AppModel {

    func historyProvider(for topic: String) -> String? { providerByTopic[topic] }
    /// The etag of the `history` read held, which the next read names.

    /// How long a voice note may run, in seconds: Vendetta's limit as it last
    /// said it, recorded to and then sent as it is.
    var voiceLimit: Int { VoiceLimit.seconds(server: state.voiceMaxSeconds) }

    func blobURL(_ id: String) async -> URL? {
        if let url = blobs.url(id) { return url }
        guard isOnline else { return nil }
        if let file = LogFile(blob: id) { return await log.file(id, file) }
        return await withCheckedContinuation { continuation in
            let first = blobWaiters[id] == nil
            blobWaiters[id, default: []].append(continuation)
            if first {
                let attempt = (fetchTries[id] ?? 0) + 1
                fetchTries[id] = attempt
                // The request ID names the blob, so a refusal fails only its own fetch.
                let task = send(["type": "fetch", "blob": .string(id), "request": .string(Self.fetchPrefix + id)])
                Task { [weak self] in
                    if await task.value == false {
                        self?.failFetch(id)
                        return
                    }
                    // A reply lost to a reconnect must not leave a spinner forever.
                    try? await Task.sleep(nanoseconds: Self.fetchTimeout)
                    if self?.fetchTries[id] == attempt { self?.failFetch(id) }
                }
            }
        }
    }

    static let words = requestWords()
    static let fetchTimeout = UInt64(words.fetchTimeoutMs) * 1_000_000
    static let fetchPrefix = "fetch:"

    func failFetch(_ id: String) {
        blobWaiters.removeValue(forKey: id)?.forEach { $0.resume(returning: nil) }
    }

    /// A view stopped trying to fetch `id`: offered again after 30 s, then after 2 minutes, as a
    /// failure on a connection that stays up passes; past those, it stays failed until a reconnect
    /// (or a new blob ID).
    func gaveUpFetch(_ id: String) {
        guard let pause = unfetched.gaveUp(id: id) else { return }
        fetchLater[id] = Task { [weak self] in
            try? await Task.sleep(nanoseconds: UInt64(pause) * 1_000_000)
            guard !Task.isCancelled, let self else { return }
            self.fetchLater[id] = nil
            guard self.unfetched.pauseEnded(id: id) else { return }
            self.fetchRounds[id, default: 0] += 1
        }
    }

    /// Offers again each attachment given up on before a reconnect, whose pauses start over.
    func offerFetchesAgain() {
        for id in unfetched.welcome() {
            fetchLater.removeValue(forKey: id)?.cancel()
            fetchRounds[id, default: 0] += 1
        }
    }

    // MARK: Alerts

    /// every piece arrived.
    func narrate(_ text: String, piece: @escaping @MainActor (Data, TimeInterval?) -> Void) async -> Bool {
        guard state.narration else { return false }
        let id = UUID().uuidString
        narrations[id] = piece
        defer { narrations[id] = nil }
        // The server bounds each step; this only ends a reading it never finishes.
        guard case .done = await request(["type": "narrate", "text": .string(text)], id: id, timeout: 300) else {
            return false
        }
        return true
    }

    // MARK: Voice mode

    /// Voice mode can start: a call, turns transcribed, or voice away (stays shown to say so).
    var voiceModeOn: Bool { voiceConversation || listing.transcription || listing.transcriptionAway != nil }

    /// Why the microphone stays off: the agent's conversation can't go on, or its host, sandbox or share is out of
    /// reach. The root chat always hears: talking there starts the Master.
    func unheard(_ topic: String?) -> Toast? {
        guard let topic, let chat = state.topics[topic], chat.ended != nil || outOfReach(chat) != nil else { return nil }
        return Toast(text: "\(listing.displayName(topic)) can't hear you now", isError: true)
    }

    /// `input` stands in for the microphone in tests. Where Vendetta offers calls, a call.
    func startVoiceMode(topic: String?, input: (any VoiceInput)? = nil) {
        forgetAsked()
        if let unheard = unheard(topic) {
            toast = unheard
            return
        }
        if voiceConversation, input == nil { return startVoiceCall(topic: topic) }
        guard state.transcription else {
            toast = Toast(text: state.transcriptionAway ?? "Voice is off: Vendetta has no transcription set up.", isError: true)
            return
        }
        // Talking to one agent ends the open line.
        if command != nil { leaveCommand() }
        endVoiceCall()
        voiceMode?.end()
        let mode = VoiceMode(topic: topic, model: self, speaker: speaker, input: input)
        voiceMode = mode
        mode.start()
    }

    func endVoiceMode() {
        forgetAsked()
        voiceMode?.end()
        voiceMode = nil
        endVoiceCall()
    }

    // MARK: Voice calls

    /// A call about `topic`'s agent, the Master's when it is the Master's chat.
    func startVoiceCall(topic: String?) {
        if command != nil { leaveCommand() }
        voiceMode?.end()
        voiceMode = nil
        speaker.stop()
        voiceCall?.stop()
        let host = VoiceCallHost(
            request: { [weak self] fields in await self?.request(fields, timeout: 20) ?? .failed("") },
            send: { [weak self] frame in self?.send(frame) },
            toast: { [weak self] text, error in self?.toast = Toast(text: text, isError: error) },
            ended: { [weak self] ended in
                guard let self, self.voiceCall === ended else { return }
                self.voiceCall = nil
            })
        let master = topic.map { listing.topics[$0]?.master == true } ?? true
        let call = VoiceCall(topic: master ? nil : topic, host: host, modules: voiceTransports)
        voiceCall = call
        Task { await call.start() }
    }

    func endVoiceCall() {
        voiceCall?.stop()
        voiceCall = nil
    }

    /// The chat the call is about: the Master's for the Master.
    var voiceCallTopic: String? {
        guard let call = voiceCall else { return nil }
        return call.topic ?? listing.tree().master?.id
    }

    /// The call talks to this chat.
    func callTalks(to topic: String?) -> Bool {
        guard let call = voiceCall else { return false }
        if call.topic == nil { return topic == nil || listing.topics[topic ?? ""]?.master == true }
        return call.topic == topic
    }

    /// `voice_started` settles its request; `voice` and `voice_provider` go to the call.
    func takeVoice(_ event: JSON) {
        switch event["type"].string {
        case "voice_started":
            guard let request = event["request"].string else { return }
            settle(request, event["ok"].bool == true ? .done(event) : .failed(event["message"].string ?? "Vendetta didn't start the conversation."))
        case "voice":
            if let voice = try? event.decode(WireVoiceCall.self) { voiceCall?.voice(voice) }
        case "voice_provider":
            if let provider = try? event.decode(WireVoiceCallProvider.self) { voiceCall?.provider(provider) }
        default:
            break
        }
    }

    // MARK: Requests

    /// How a schedule or task request ended. `uncertain` means it reached
    /// Vendetta and may or may not have taken effect; nothing is ever resent.
    enum RequestOutcome: Equatable {
        case done(JSON)
        case failed(String)
        case uncertain(String)
    }

    /// How long a request waits for its reply: 45 s, or `VENDETTA_TEST_REQUEST_MS` in a
    /// debug build's tests, as isim's slow frames can hold a reply past it.
    static let requestTimeout: Double = {
        #if DEBUG
            if let ms = ProcessInfo.processInfo.environment["VENDETTA_TEST_REQUEST_MS"].flatMap(Double.init) { return ms / 1000 }
        #endif
        return 45
    }()

    /// As long as the server gives what stops or starts an agent, and past it: a sandbox
    /// that starts for one takes minutes.
    static let runTimeout: Double = 200

    /// Sends one request and waits for its own reply.
    func request(_ kind: String, _ action: String, _ args: JSON = .null, timeout: Double = AppModel.requestTimeout) async -> RequestOutcome {
        var frame: [String: JSON] = ["type": .string(kind), "action": .string(action)]
        if args != .null { frame["args"] = args }
        return await request(frame, timeout: timeout)
    }

    /// Sends a frame under a fresh request ID and waits for its own reply. A
    /// read the server refused as busy, having run nothing, is asked again
    /// under the same ID after a pause; nothing else is ever resent.
    func request(_ fields: [String: JSON], id: String = UUID().uuidString, timeout: Double = AppModel.requestTimeout) async -> RequestOutcome {
        let kind = requestKind(kind: fields["type"]?.string ?? "", action: fields["action"]?.string ?? "")
        var outcome = await requestOnce(fields, id: id, timeout: timeout, resent: kind.resent)
        guard kind.read else {
            busyRefused.remove(id)
            return outcome
        }
        var tries: UInt32 = 0
        while case .failed = outcome, let pause = requestBusyPause(tries: tries), busyRefused.remove(id) != nil {
            tries += 1
            refusals.removeValue(forKey: id)
            try? await Task.sleep(nanoseconds: UInt64(pause) * 1_000_000)
            outcome = await requestOnce(fields, id: id, timeout: timeout, resent: kind.resent)
        }
        busyRefused.remove(id)
        return outcome
    }

    private func requestOnce(_ fields: [String: JSON], id: String, timeout: Double, resent: Bool) async -> RequestOutcome {
        var frame = fields
        frame["request"] = .string(id)
        return await withCheckedContinuation { continuation in
            requests[id] = continuation
            if resent { unansweredRequests[id] = unansweredRequest(.object(frame)) }
            let sent = send(.object(frame))
            Task { [weak self] in
                guard await sent.value else {
                    self?.settle(id, .failed(Self.words.offline))
                    return
                }
                try? await Task.sleep(nanoseconds: UInt64(timeout * 1_000_000_000))
                self?.settle(id, .uncertain(Self.words.timedOut))
            }
        }
    }

    func settle(_ id: String, _ outcome: RequestOutcome) {
        unansweredRequests[id] = nil
        requests.removeValue(forKey: id)?.resume(returning: outcome)
    }

    // MARK: Queued messages

    /// One change to a chat's queue; the server's `queue` event updates the view.
    @discardableResult
    func queue(
        _ action: String, topic: String, id: String? = nil, text: String? = nil, index: Int? = nil, mentions: JSON = []
    ) async -> Bool {
        // A read-only chat's queue is shown, never changed: its worker would refuse it.
        guard !refusedUnreachable(topic) else { return false }
        var frame: [String: JSON] = ["type": "queue", "action": .string(action), "topic": .string(topic)]
        if let id { frame["id"] = .string(id) }
        if let text { frame["text"] = .string(text) }
        if mentions != [] { frame["mentions"] = mentions }
        if let index { frame["index"] = .number(Double(index)) }
        switch await request(frame) {
        case .done:
            return true
        case .failed(let message), .uncertain(let message):
            Haptics.error()
            toast = Toast(text: message, isError: true)
            return false
        }
    }

    /// Queues a chat's draft for after the turn. It stays the draft until the server took it,
    /// and past that where the owner has changed it since.
    func queueDraft(_ text: String, topic: String, mentions: JSON = []) async {
        let typed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !typed.isEmpty, queueing[topic] == nil else { return }
        queueing[topic] = typed
        setDraft(text, for: topic)
        if await queue("add", topic: topic, text: typed, mentions: mentions) {
            if draft(topic).trimmingCharacters(in: .whitespacesAndNewlines) == typed { setDraft("", for: topic) }
            queuedDraft = QueuedDraft(topic: topic, text: typed)
        }
        queueing[topic] = nil
    }

    // MARK: Push

}
