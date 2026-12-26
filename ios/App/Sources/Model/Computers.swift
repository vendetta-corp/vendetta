import Foundation
import LiveActivity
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
        blobs.clear()
        drafts.clearAll()
        if let suite { defaults.removePersistentDomain(forName: suite) }
    }
}

/// The computers this device can connect to and the one it shows, each with a model of its own.
@MainActor @Observable
final class Computers {
    private static let chosenKey = "computer", workersKey = "computers", usedKey = "computersUsed"
    static let keys = [chosenKey, workersKey, usedKey]

    private(set) var model: AppModel
    /// The coordinator's workers, as it last listed them; none when the paired server is a worker itself.
    private(set) var workers: [Computer]
    @ObservationIgnored private var models: [String: AppModel] = [:]
    @ObservationIgnored private let make: (Computer, Computer?) -> AppModel
    @ObservationIgnored private let stores: (Computer) -> ComputerStores
    /// The paired server's address, for while another computer is shown.
    @ObservationIgnored private var server: URL?
    @ObservationIgnored private let defaults: UserDefaults

    init(
        factory: SocketFactory, keychain: CredentialStore, defaults: UserDefaults = .standard,
        paths: @escaping () -> PathSource? = { SystemPathSource() },
        stores: @escaping (Computer) -> ComputerStores = ComputerStores.standard
    ) {
        func read<T: Decodable>(_ key: String) -> T? {
            defaults.data(forKey: key).flatMap { try? JSONDecoder().decode(T.self, from: $0) }
        }
        (self.defaults, self.stores) = (defaults, stores)
        server = keychain.load()?.server
        make = { computer, chosen in
            let stores = stores(computer)
            return AppModel(
                factory: factory, keychain: keychain, persistence: stores.persistence, blobs: stores.blobs, paths: paths(),
                defaults: stores.defaults, drafts: stores.drafts, chosen: chosen)
        }
        workers = read(Self.workersKey) ?? []
        let chosen: Computer? = server == nil ? nil : read(Self.chosenKey)
        let shown = chosen ?? Computer(id: Computer.paired, name: "")
        model = make(shown, chosen)
        models[shown.id] = model
        model.computers = self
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

    /// The one connected to now: before a choice, the worker serving while the coordinator doesn't answer.
    var name: String { model.direct?.name ?? current.name }

    /// What to say while the chosen one can't be reached; nil while it can, and before a choice.
    var unreached: String? {
        guard model.chosen != nil else { return nil }
        switch model.link {
        case .waiting: return "Can't reach \(name). Choose another"
        case .refused(_, let message): return "\(name): \(message) Choose another"
        default: return nil
        }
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
            left.leave()
            next.foreground = foreground
            next.pushToken = left.pushToken
            model = next
        }
        next.hold(computer)
    }

    /// The paired server's model, shown: pairing and unpairing are its own.
    func paired() -> AppModel {
        choose(home)
        return model
    }

    /// Unpaired: nothing of any computer stays.
    func forget() {
        for id in defaults.stringArray(forKey: Self.usedKey) ?? [] {
            stores(Computer(id: id, name: "")).erase()
            models[id] = nil
        }
        workers = []
        Self.keys.forEach(defaults.removeObject)
    }

    private func held(_ computer: Computer) -> AppModel {
        if let model = models[computer.id] { return model }
        let model = make(computer, computer)
        model.computers = self
        models[computer.id] = model
        return model
    }

    /// The computer a push came from, when it is another than the one shown.
    func sender(of target: PushTarget) -> Computer? {
        let sender: Computer
        switch target.sender {
        case .here: return nil
        case .paired: sender = home
        case .worker(let id):
            if model.direct?.id == id { return nil }
            sender = workers.first { $0.id == id } ?? home
        }
        return sender.id == current.id ? nil : sender
    }

    /// Opens a push's chat on the computer it came from, and says the app moved there.
    func follow(_ target: PushTarget, to sender: Computer) {
        guard sender.url != nil else {
            model.toast = AppModel.Toast(text: "That chat is on \(sender.name), which has no address for this iPhone", isError: true)
            return
        }
        choose(sender)
        model.openPush(PushTarget(topic: target.topic, fleetKey: target.fleetKey))
        model.toast = AppModel.Toast(text: "Switched to \(sender.name) to open this chat", stays: true)
    }

    /// The lock screen's answers run here, even when iOS started the app only for one: installed at launch, before
    /// any window, and connecting on demand. The paired server's, whose Live Activity asked.
    func installLiveAnswers() {
        LiveAnswer.handler = { [weak self] topic, message, data in
            await self?.answer(topic: topic, message: message, data: data) ?? "Not sent: Vendetta is not running"
        }
    }

    func answer(topic: String, message: String, data: String) async -> String? {
        let paired = held(home)
        if paired !== model { paired.foreground = false }
        defer { if paired !== model { paired.leave() } }
        return await paired.answerFromLiveActivity(topic: topic, message: message, data: data)
    }
}
