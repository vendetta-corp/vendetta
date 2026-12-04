import Foundation

// MARK: VM sizes

/// A VM's sizes as the worker takes them (`VmSize`): each omitted is `[vms]`'s.
public struct VmSize: Equatable, Sendable {
    public var cpus: Int?
    /// `"4g"`.
    public var memory: String?
    /// `"40G"`.
    public var disk: String?

    public init(cpus: Int? = nil, memory: String? = nil, disk: String? = nil) {
        self.cpus = cpus
        self.memory = memory
        self.disk = disk
    }

    public init(json: JSON) {
        self.init(cpus: json["cpus"].int, memory: json["memory"].string, disk: json["disk"].string)
    }

    public var isEmpty: Bool { cpus == nil && memory == nil && disk == nil }

    public var json: JSON {
        var fields: [String: JSON] = [:]
        if let cpus { fields["cpus"] = .number(Double(cpus)) }
        if let memory { fields["memory"] = .string(memory) }
        if let disk { fields["disk"] = .string(disk) }
        return .object(fields)
    }

    /// The sizes chosen in whole GB, with only those that differ from `defaults` set.
    public static func chosen(cpus: Int, memoryGB: Int, diskGB: Int, defaults: VmSize) -> VmSize {
        VmSize(
            cpus: cpus == defaults.cpus ? nil : cpus,
            memory: memoryGB == defaults.memoryGB ? nil : "\(memoryGB)g",
            disk: diskGB == defaults.diskGB ? nil : "\(diskGB)G")
    }

    /// The memory in whole GB, rounded up; nil when unset or unreadable.
    public var memoryGB: Int? { memory.flatMap(Self.bytes).map(Self.wholeGB) }
    public var diskGB: Int? { disk.flatMap(Self.bytes).map(Self.wholeGB) }

    /// `"4g"`, `"40G"`, `"512m"`, `"1T"`, or plain bytes, as the worker reads them (powers of 1024).
    public static func bytes(_ text: String) -> UInt64? {
        let trimmed = text.trimmingCharacters(in: .whitespaces).lowercased()
        var digits = trimmed
        var unit: UInt64 = 1
        // "4GiB" and "4GB" read as "4g".
        for suffix in ["ib", "b"] where digits.hasSuffix(suffix) {
            let stripped = String(digits.dropLast(suffix.count))
            if let last = stripped.last, "kmgt".contains(last) {
                digits = stripped
                break
            }
        }
        if let last = digits.last, let power = ["k": 1, "m": 2, "g": 3, "t": 4][String(last)] {
            unit = (0..<power).reduce(1) { value, _ in value * 1024 }
            digits = String(digits.dropLast())
        }
        guard let value = Double(digits), value >= 0 else { return nil }
        return UInt64((value * Double(unit)).rounded())
    }

    static func wholeGB(_ bytes: UInt64) -> Int {
        Int((Double(bytes) / 1_073_741_824).rounded(.up))
    }
}

/// Bytes as the apps show a VM's: `4 GB`, `12.1 GB`, `512 MB`.
public func vmBytes(_ bytes: UInt64) -> String {
    let gb = Double(bytes) / 1_073_741_824
    if gb >= 100 || (gb >= 1 && gb.rounded() == gb) { return "\(Int(gb.rounded())) GB" }
    if gb >= 1 { return String(format: "%.1f GB", gb) }
    let mb = Double(bytes) / 1_048_576
    return "\(Int(mb.rounded())) MB"
}

/// The VM folder's bytes: allocated, the budget, and what is left.
public struct VmBudget: Equatable, Sendable {
    public var used: UInt64
    public var total: UInt64
    public var free: UInt64

    public init(used: UInt64 = 0, total: UInt64 = 0, free: UInt64 = 0) {
        self.used = used
        self.total = total
        self.free = free
    }

    public init(json: JSON) {
        self.init(used: json["used"].uint64, total: json["total"].uint64, free: json["free"].uint64)
    }

    /// "VM folder: 14 GB of 40 GB used"; nil with no budget.
    public var line: String? {
        total == 0 ? nil : "VM folder: \(vmBytes(used)) of \(vmBytes(total)) used"
    }
}

extension JSON {
    var uint64: UInt64 { number.map { UInt64(max(0, $0)) } ?? 0 }
}

/// What the apps call a VM kind or runtime: `Container`, `VM`, `Micro VM`.
public func vmKindName(_ kind: String) -> String {
    switch kind {
    case "container": "Container"
    case "vm": "VM"
    case "microvm": "Micro VM"
    default: kind
    }
}

// MARK: Sandbox runtimes

/// `projects runtimes`: what a new sandbox project can run on here.
public struct SandboxRuntimes: Equatable, Sendable {
    public struct Runtime: Equatable, Sendable, Identifiable {
        /// The provisioner, as `create`'s `runtime` takes it: `podman`, `vm`, `microvm`.
        public var runtime: String
        /// `container`, `vm`, or `microvm`.
        public var kind: String
        public var available: Bool
        public var reason: String?
        public var isDefault: Bool
        public var defaults: VmSize?
        public var id: String { runtime }
        public var name: String { vmKindName(kind) }
        public var isVM: Bool { kind != "container" }

        public init(runtime: String, kind: String, available: Bool, reason: String? = nil, isDefault: Bool = false, defaults: VmSize? = nil) {
            self.runtime = runtime
            self.kind = kind
            self.available = available
            self.reason = reason
            self.isDefault = isDefault
            self.defaults = defaults
        }
    }

    public var runtimes: [Runtime]
    public var budget: VmBudget

    public init(runtimes: [Runtime] = [], budget: VmBudget = VmBudget()) {
        self.runtimes = runtimes
        self.budget = budget
    }

    public init(json: JSON) {
        self.init(
            runtimes: (json["runtimes"].array ?? []).compactMap { item in
                guard let runtime = item["runtime"].string, let kind = item["kind"].string else { return nil }
                return Runtime(
                    runtime: runtime, kind: kind, available: item["available"].bool ?? false, reason: item["reason"].string,
                    isDefault: item["default"].bool ?? false, defaults: item["defaults"].object.map { _ in VmSize(json: item["defaults"]) })
            },
            budget: VmBudget(json: json["budget"]))
    }

    /// Those a new project can take, in the worker's order.
    public var available: [Runtime] { runtimes.filter(\.available) }
    /// Those that cannot run here, each with why.
    public var unavailable: [Runtime] { runtimes.filter { !$0.available } }
    /// Whether to offer a choice at all: some VM runtime is listed.
    public var offersVMs: Bool { runtimes.contains(where: \.isVM) }
    /// The one a new project starts on: the default when it can run, else the first that can.
    public var initial: Runtime? { available.first(where: \.isDefault) ?? available.first }

    /// "Micro VM can't run here: no /dev/kvm."
    public static func whyNot(_ runtime: Runtime, on worker: String? = nil) -> String {
        let place = worker.map { "on \($0)" } ?? "here"
        let reason = (runtime.reason?.isEmpty == false ? runtime.reason! : "not installed")
            .trimmingCharacters(in: CharacterSet(charactersIn: ". "))
        return "\(runtime.name) can't run \(place): \(reason)."
    }
}

// MARK: Hosts

/// `hosts options`: the kinds a worker can make, their defaults, its budget.
public struct HostOptions: Equatable, Sendable {
    public struct Kind: Equatable, Sendable, Identifiable {
        public var kind: String
        public var available: Bool
        public var reason: String?
        public var defaults: VmSize
        public var id: String { kind }
        public var name: String { vmKindName(kind) }

        public init(kind: String, available: Bool, reason: String? = nil, defaults: VmSize = VmSize()) {
            self.kind = kind
            self.available = available
            self.reason = reason
            self.defaults = defaults
        }
    }

    /// The worker that answered; nil when the server named none.
    public var worker: String?
    public var kinds: [Kind]
    public var budget: VmBudget
    public var canEnroll: Bool

    public init(worker: String? = nil, kinds: [Kind] = [], budget: VmBudget = VmBudget(), canEnroll: Bool = false) {
        self.worker = worker
        self.kinds = kinds
        self.budget = budget
        self.canEnroll = canEnroll
    }

    public init(json: JSON) {
        self.init(
            worker: json["worker"].string,
            kinds: (json["kinds"].array ?? []).compactMap { item in
                guard let kind = item["kind"].string else { return nil }
                return Kind(kind: kind, available: item["available"].bool ?? false, reason: item["reason"].string, defaults: VmSize(json: item["defaults"]))
            },
            budget: VmBudget(json: json["budget"]), canEnroll: json["can_enroll"].bool ?? false)
    }

    /// The kinds it can make now.
    public var available: [Kind] { canEnroll ? kinds.filter(\.available) : [] }
    public var makesHosts: Bool { !available.isEmpty }

    /// Why it makes none, in words; nil when it does.
    public var whyNone: String? {
        guard !makesHosts else { return nil }
        if kinds.contains(where: \.available) { return "Makes no hosts: not joined to a coordinator." }
        let reason = kinds.compactMap(\.reason).first(where: { !$0.isEmpty }) ?? "no VM runtime installed"
        return "Makes no hosts: \(reason.trimmingCharacters(in: CharacterSet(charactersIn: ". ")))."
    }
}

/// One host a worker made (`host_list`'s entry).
public struct MadeHost: Equatable, Sendable, Identifiable {
    public var name: String
    public var kind: String
    public var state: String
    public var cpus: Int
    public var memory: UInt64
    public var disk: UInt64
    public var diskUsed: UInt64
    public var workerID: String?
    public var linked: Bool
    /// The worker that made it, as the fleet names it; nil for the one the app is relayed through
    /// when the server named none.
    public var parent: String?
    public var id: String { "\(parent ?? "")/\(name)" }

    public init(
        name: String, kind: String, state: String, cpus: Int = 0, memory: UInt64 = 0, disk: UInt64 = 0, diskUsed: UInt64 = 0,
        workerID: String? = nil, linked: Bool = false, parent: String? = nil
    ) {
        self.name = name
        self.kind = kind
        self.state = state
        self.cpus = cpus
        self.memory = memory
        self.disk = disk
        self.diskUsed = diskUsed
        self.workerID = workerID
        self.linked = linked
        self.parent = parent
    }

    public init?(json: JSON, parent: String?) {
        guard let name = json["name"].string else { return nil }
        self.init(
            name: name, kind: json["kind"].string ?? "vm", state: json["state"].string ?? "missing", cpus: json["cpus"].int ?? 0,
            memory: json["memory"].uint64, disk: json["disk"].uint64, diskUsed: json["disk_used"].uint64,
            workerID: json["worker_id"].string, linked: json["linked"].bool ?? false, parent: parent)
    }

    /// `hosts list`'s hosts, each with the worker that answered.
    public static func list(_ json: JSON, parent: String?) -> [MadeHost] {
        let parent = json["worker"].string ?? parent
        return (json["hosts"].array ?? []).compactMap { MadeHost(json: $0, parent: parent) }.sorted { $0.name < $1.name }
    }

    public var kindName: String { vmKindName(kind) }

    public var stateName: String {
        switch state {
        case "running": "Running"
        case "stopped": "Stopped"
        case "busy": "Busy"
        case "creating": "Creating"
        case "updating": "Updating"
        case "missing": "Missing"
        default: state.capitalized
        }
    }

    /// "2 CPUs · 4 GB · 40 GB".
    public var sizes: String {
        "\(cpus) \(cpus == 1 ? "CPU" : "CPUs") · \(vmBytes(memory)) · \(vmBytes(disk))"
    }

    /// "12.1 GB of 40 GB".
    public var diskUse: String { "\(vmBytes(diskUsed)) of \(vmBytes(disk))" }

    public var canStart: Bool { state == "stopped" }
    public var canStop: Bool { state == "running" }
    /// Update and Destroy: not while a job or its VMM changes it.
    public var canChange: Bool { !["busy", "creating", "updating"].contains(state) }
}

/// A host's name as the worker takes it: `a-z 0-9 -`, lowercased; nil when another character is in it.
public func hostName(_ typed: String) -> String? {
    let name = typed.trimmingCharacters(in: .whitespaces).lowercased()
    guard !name.isEmpty, !name.hasPrefix("-"), !name.hasSuffix("-"),
        name.unicodeScalars.allSatisfy({ ("a"..."z").contains($0) || ("0"..."9").contains($0) || $0 == "-" })
    else { return nil }
    return name
}

/// Tags as typed: split on commas and spaces, empty ones dropped, in order, each once.
public func hostTags(_ typed: String) -> [String] {
    var seen = Set<String>()
    return typed.split(whereSeparator: { $0 == "," || $0.isWhitespace }).map(String.init).filter { seen.insert($0).inserted }
}

/// The agents a `host_busy` refusal names ("agents run on lab: Fix login, Review PR. Stop
/// them first"); nil for any other refusal.
public func hostBusyAgents(_ message: String) -> [String]? {
    guard let range = message.range(of: "agents run on ") else { return nil }
    let rest = message[range.upperBound...]
    guard let colon = rest.range(of: ": ") else { return nil }
    var list = String(rest[colon.upperBound...])
    if let end = list.range(of: ". Stop them first", options: .backwards) { list = String(list[..<end.lowerBound]) }
    list = list.trimmingCharacters(in: CharacterSet(charactersIn: ". "))
    let agents = list.components(separatedBy: ", ").filter { !$0.isEmpty }
    return agents.isEmpty ? nil : agents
}

// MARK: Host jobs

extension WireJobKind {
    /// A made host's job: create, start, stop, update, or destroy.
    public var isHost: Bool { [.hostCreate, .hostStart, .hostStop, .hostUpdate, .hostDestroy].contains(self) }
}

extension Jobs {
    /// Whether a host job started, moved to another state, or ended since `before`: the hosts change.
    public func hostJobsChanged(since before: Jobs) -> Bool {
        let was = Dictionary(before.all.map { ($0.id, $0.state) }, uniquingKeysWith: { first, _ in first })
        return all.contains { $0.kind.isHost && was[$0.id] != $0.state }
    }

    /// The newest job on a made host, of any host kind.
    public func host(_ name: String) -> WireJob? {
        all.first { $0.kind.isHost && $0.target == name }
    }
}
