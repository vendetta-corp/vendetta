import Foundation
import LiveActivity
import ShareQueue
import UIKit
import VendettaKit

/// What the app can connect to: the server it is paired with, or a worker that server's coordinator named.
struct Computer: Codable, Equatable, Identifiable {
    static let paired = "paired"
    var id: String
    var name: String
    /// Its app's address; nil for one without, which the app can't connect to.
    var url: URL?
    var isPaired: Bool { id == Self.paired }
}

/// Where this device keeps one computer's chats, drafts and unsent files. Each app numbers its own chats, so none are shared.
struct ComputerStores {
    var defaults = UserDefaults.standard
    var persistence = StatePersistence.standard()
    var blobs = BlobCache.standard()
    var drafts = DraftAttachments.shared
    /// The name `defaults` has, for one that is not the app's own.
    var suite: String?

    static func standard(_ computer: Computer) -> Self {
        if computer.isPaired { return Self() }
        let folders = FileManager.default
        let support = folders.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
        let caches = folders.urls(for: .cachesDirectory, in: .userDomainMask)[0]
        return .at(support.appendingPathComponent("computers"), computer, caches: caches.appendingPathComponent("computers"))
    }

    /// Empty, for while what the device keeps can't be read: nothing of that is read, written or removed.
    static func standIn() -> Self {
        .at(FileManager.default.temporaryDirectory.appendingPathComponent("locked"), Computer(id: "locked", name: ""))
    }

    /// Under `base`; the paired server's defaults and drafts stay the app's own.
    static func at(_ base: URL, _ computer: Computer, caches: URL? = nil) -> Self {
        let name = computer.id.filter { $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-") }
        let folder = computer.isPaired ? base : base.appendingPathComponent(name, isDirectory: true)
        let cached = caches?.appendingPathComponent(name, isDirectory: true) ?? folder
        let suite = computer.isPaired ? nil : "vendetta-computer-\(name)"
        return Self(
            defaults: suite.flatMap(UserDefaults.init(suiteName:)) ?? .standard,
            persistence: StatePersistence(url: folder.appendingPathComponent("state.json")),
            blobs: BlobCache(directory: cached.appendingPathComponent("blobs"), kept: folder.appendingPathComponent("kept")),
            drafts: suite == nil ? .shared : DraftAttachments(directory: folder.appendingPathComponent("drafts")), suite: suite)
    }

    func erase() {
        persistence.clear()
        LogStore(beside: persistence).clear()
        blobs.clear()
        drafts.clearAll()
        if let suite { defaults.removePersistentDomain(forName: suite) }
    }
}

/// The computers this device can connect to and the one it shows, each with a model of its own.
@MainActor @Observable
final class Computers {
    private static let chosenKey = "computer", workersKey = "computers", usedKey = "computersUsed", sharesKey = "computerShares"
    static let keys = [chosenKey, workersKey, usedKey, sharesKey]

    private(set) var model: AppModel
    /// The coordinator's workers, as it last listed them; none when the paired server is a worker itself.
    private(set) var workers: [Computer]
    @ObservationIgnored private var models: [String: AppModel] = [:]
    @ObservationIgnored private let make: (Computer, Computer?) -> AppModel
    @ObservationIgnored private let keychain: CredentialStore
    /// Started before the first unlock: `model` is an empty stand-in, until `unlock`.
    @ObservationIgnored private var locked: Bool
    @ObservationIgnored private let stores: (Computer) -> ComputerStores
    /// The paired server's address, for while another computer is shown.
    @ObservationIgnored private var server: URL?
    @ObservationIgnored private let defaults: UserDefaults
    /// What other apps shared with this one; none in tests that name no queue.
    @ObservationIgnored var shares: () -> ShareQueue? = { VendettaApp.testing || VendettaApp.hostsUnitTests ? nil : .shared() }

    /// What an earlier run of the app left unsent was put back: once a run, as what is taken now is being sent.
    @ObservationIgnored var sharesRestored = false
    /// The iPhone's Live Activities, one list for every model: the coordinator updates them whichever is on screen.
    @ObservationIgnored private let live = LiveActivities()
    /// Whether the coordinator has this iPhone's tokens, told while another computer is on screen.
    private(set) var reported = false
    /// They changed since it was told, or it was not told yet.
    @ObservationIgnored private var due = true
    @ObservationIgnored private var reporting: Task<Void, Never>?
    /// Answers from the lock screen on their way.
    @ObservationIgnored private var answering = 0

    init(
        factory: SocketFactory, keychain: CredentialStore, defaults: UserDefaults = .standard,
        paths: @escaping () -> PathSource? = { SystemPathSource() },
        stores: @escaping (Computer) -> ComputerStores = ComputerStores.standard
    ) {
        (self.defaults, self.stores, self.keychain) = (defaults, stores, keychain)
        make = { computer, chosen in
            let stores = stores(computer)
            return AppModel(
                factory: factory, keychain: keychain, persistence: stores.persistence, blobs: stores.blobs, paths: paths(),
                defaults: stores.defaults, drafts: stores.drafts, chosen: chosen)
        }
        locked = keychain.locked
        if locked {
            let none = ComputerStores.standIn()
            workers = []
            model = AppModel(
                factory: factory, keychain: MemoryCredentialStore(), persistence: none.persistence, blobs: none.blobs, paths: nil,
                defaults: none.defaults, drafts: none.drafts)
            models[Computer.paired] = model
        } else {
            let kept = Self.kept(keychain, defaults)
            (server, workers) = (kept.server, kept.workers)
            model = make(kept.shown, kept.chosen)
            models[kept.shown.id] = model
        }
        model.computers = self
        model.liveActivities = live
    }

    /// What this device keeps: the paired server, its workers, the owner's choice and the computer to show.
    private static func kept(
        _ keychain: CredentialStore, _ defaults: UserDefaults
    ) -> (server: URL?, workers: [Computer], chosen: Computer?, shown: Computer) {
        func read<T: Decodable>(_ key: String) -> T? {
            defaults.data(forKey: key).flatMap { try? JSONDecoder().decode(T.self, from: $0) }
        }
        let server = keychain.load()?.server
        let chosen: Computer? = server == nil ? nil : read(chosenKey)
        return (server, read(workersKey) ?? [], chosen, chosen ?? Computer(id: Computer.paired, name: ""))
    }

    /// Once the iPhone was unlocked, a model of what it keeps takes the stand-in's place. Asked whenever something
    /// reaches the app from outside, as it may sleep through the unlock.
    func unlock() {
        guard locked, !keychain.locked else { return }
        locked = false
        let standIn = model
        let kept = Self.kept(keychain, defaults)
        (server, workers, models) = (kept.server, kept.workers, [:])
        let next = make(kept.shown, kept.chosen)
        next.computers = self
        next.liveActivities = live
        next.pushToken = standIn.pushToken
        models[kept.shown.id] = next
        model = next
        if standIn.foreground { next.start() } else { next.launchedInBackground() }
    }

    /// The server this device is paired with: the coordinator, once it named its workers.
    private var home: Computer {
        let url = model.away ? server : model.server
        return Computer(id: Computer.paired, name: workers.isEmpty ? url?.host() ?? "Vendetta" : "Coordinator", url: url)
    }

    /// Those to choose from, the coordinator first.
    var all: [Computer] { [home] + workers }

    var current: Computer {
        guard let chosen = model.chosen, !chosen.isPaired else { return home }
        return workers.first { $0.id == chosen.id } ?? chosen
    }

    /// The one connected to, or tried until it answers.
    var name: String { current.name }

    /// What to say while it can't be reached; nil while it can, and with no other to choose.
    var unreached: String? {
        guard model.chosen != nil || !workers.isEmpty, let missed = model.missed else { return nil }
        return missed.isEmpty ? "Can't reach \(name). Choose another" : "\(name): \(missed) Choose another"
    }

    /// The coordinator's list; an empty one keeps those known.
    func remember(_ listed: [WireWorkerAddress]) {
        let next = listed.filter { $0.run == nil }.map { worker in
            // This device's token goes there: never over plain text.
            let url = worker.url.flatMap(URL.init(string:)).flatMap { $0.scheme == "wss" || PairingLink.loopbackPlainText ? $0 : nil }
            return Computer(id: worker.id, name: worker.name, url: url)
        }.sorted { $0.name < $1.name }
        guard !next.isEmpty, next != workers else { return }
        workers = next
        defaults.set(try? JSONEncoder().encode(next), forKey: Self.workersKey)
    }

    /// Connects to `computer` and stays with it.
    func choose(_ computer: Computer) {
        guard computer.url != nil, model.chosen?.id != computer.id else { return }
        defaults.set(try? JSONEncoder().encode(computer), forKey: Self.chosenKey)
        if !computer.isPaired {
            defaults.set(Array(Set(defaults.stringArray(forKey: Self.usedKey) ?? []).union([computer.id])), forKey: Self.usedKey)
        }
        if !model.away { server = model.server }
        let next = held(computer)
        if next !== model {
            let left = model
            let foreground = left.foreground
            if !left.away {
                reported = left.isOnline && (left.liveRegistration != nil || !left.liveSupported)
                due = !reported
            }
            left.leave()
            next.foreground = foreground
            next.pushToken = left.pushToken
            next.liveStatusOn = left.liveStatusOn
            model = next
        }
        next.hold(computer)
    }

    /// The paired server's model, shown: pairing and unpairing are its own.
    func paired() -> AppModel {
        choose(home)
        return model
    }

    /// Every computer knows this iPhone by its pairing.
    func pairedAnew() { models.values.forEach { $0.pairedAnew() } }

    /// Unpaired: nothing of any computer stays.
    func forget() {
        // Before the files go: a save still under way would write them again.
        models.values.forEach { $0.log.clear() }
        for id in defaults.stringArray(forKey: Self.usedKey) ?? [] {
            stores(Computer(id: id, name: "")).erase()
            models[id] = nil
        }
        workers = []
        Self.keys.forEach(defaults.removeObject)
    }

    /// The shares waiting for one of `model`'s chats stay its own: another computer has other chats by those ids.
    func keepShares(in queue: ShareQueue, for model: AppModel) {
        keep(queue.pendingShares().filter { if case .chat = $0.target { true } else { false } }.map(\.id), in: queue, for: model)
    }

    /// Notes `ids` as `model`'s, but for those another computer has; those gone from the queue are forgotten.
    func keep(_ ids: [String], in queue: ShareQueue, for model: AppModel) {
        let kept = (defaults.dictionary(forKey: Self.sharesKey) as? [String: String] ?? [:]).filter { queue.holds($0.key) }
        let id = model.chosen?.id ?? Computer.paired
        defaults.set(kept.merging(ids.map { ($0, id) }) { had, _ in had }, forKey: Self.sharesKey)
    }

    /// Whether the share waits for another computer than `model`'s.
    func keepsShare(_ share: String, from model: AppModel) -> Bool {
        let owner = (defaults.dictionary(forKey: Self.sharesKey) as? [String: String])?[share]
        return owner != nil && owner != model.chosen?.id ?? Computer.paired
    }

    private func held(_ computer: Computer) -> AppModel {
        if let model = models[computer.id] { return model }
        let model = make(computer, computer)
        model.computers = self
        model.liveActivities = live
        models[computer.id] = model
        return model
    }

    /// The computer a push came from, when it is another than the one chosen. None before a choice: a tap chooses
    /// nothing for the owner.
    func sender(of target: PushTarget) -> Computer? {
        guard model.chosen != nil else { return nil }
        let sender: Computer
        switch target.sender {
        case .here: return nil
        case .paired: sender = home
        case .worker(let id):
            sender = workers.first { $0.id == id } ?? home
        }
        return sender.id == current.id ? nil : sender
    }

    /// Whether a push's `topic` is the number of a computer the list doesn't have: only its key finds its chat, here
    /// or on any other.
    func unknown(_ target: PushTarget) -> Bool {
        guard case .worker(let id) = target.sender, !workers.isEmpty else { return false }
        return id != model.pairedWorker && !workers.contains { $0.id == id }
    }

    /// Opens a push's chat on the computer it came from, and says the app moved there.
    func follow(_ target: PushTarget, to sender: Computer) {
        let unknown = unknown(target)
        if unknown, target.fleetKey == nil {
            model.toast = AppModel.Toast(text: "That chat is on a computer this iPhone doesn't know", isError: true)
            return
        }
        guard sender.url != nil else {
            model.toast = AppModel.Toast(text: "That chat is on \(sender.name), which has no address for this iPhone", isError: true)
            return
        }
        choose(sender)
        model.openPush(PushTarget(topic: unknown ? "" : target.topic, fleetKey: target.fleetKey, message: target.message))
        model.toast = AppModel.Toast(text: "Switched to \(sender.name) to open this chat", stays: true)
    }

    /// The coordinator's model, whose Live Activities these are.
    var coordinator: AppModel { held(home) }

    /// A token or a Live Activity changed: the coordinator hears it, on the app's link or on one of its own.
    func tokensChanged() {
        guard model.away else { return model.sendLiveActivities() }
        due = true
        report()
    }

    /// While another computer is on screen, tells the coordinator what it has not heard. One that can't be reached is
    /// tried again when the app comes back or connects, and at the next change.
    func report() {
        guard model.away, due, reporting == nil, !VendettaApp.testing else { return }
        var awake = UIBackgroundTaskIdentifier.invalid
        func rest() {
            UIApplication.shared.endBackgroundTask(awake)
            awake = .invalid
        }
        // iOS runs the app only for a moment when the server starts an activity.
        awake = UIApplication.shared.beginBackgroundTask(withName: "Tokens") { rest() }
        reporting = Task {
            // An activity and its token come one after the other.
            try? await Task.sleep(for: .milliseconds(300))
            while model.away, due {
                due = false
                reported = await coordinator.report(model.pushToken)
                if !reported {
                    due = true
                    break
                }
            }
            reporting = nil
            rest()
        }
    }

    /// The lock screen's answers run here, even when iOS started the app only for one: installed at launch, before
    /// any window, and connecting on demand. The paired server's, whose Live Activity asked.
    func installLiveAnswers() {
        LiveAnswer.handler = { [weak self] topic, message, data in
            await self?.answer(topic: topic, message: message, data: data) ?? "Not sent: Vendetta is not running"
        }
    }

    func answer(topic: String, message: String, data: String) async -> String? {
        unlock()
        let paired = held(home)
        if paired !== model { paired.foreground = false }
        // The last of several leaves: one done first would cut off the rest.
        answering += 1
        defer {
            answering -= 1
            if answering == 0, paired !== model { paired.leave() }
        }
        return await paired.answerFromLiveActivity(topic: topic, message: message, data: data)
    }
}
