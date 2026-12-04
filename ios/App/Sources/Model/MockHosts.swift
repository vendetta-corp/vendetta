import Foundation
import VendettaKit

#if DEBUG

/// Hosts and VM runtimes as the mock serves them (docs/app-protocol.md "Hosts"): the worker the
/// app is relayed through is desk, which makes VMs and micro VMs and made lab (a running VM) and
/// quick (a stopped micro VM); vm, with MUX_FLEET, makes none (no /dev/kvm). Its host jobs
/// report to `jobs list {at}`, as another worker's would.
/// Off unless MUX_HOSTS names a variant:
///   MUX_HOSTS=1       as above; new sandbox projects choose Container, VM, or Micro VM
///   MUX_HOSTS=nokvm   no worker makes hosts, and only Container runs sandboxes: each says why
///   MUX_HOSTS=busy    lab's Destroy is refused: two agents run on it
///   MUX_HOSTS=remote  vm made edge, which another device is starting: a host_start job on vm,
///                     15 s a step from vm's first read, read only with `jobs list {at: "vm"}`
enum MockHosts {
    nonisolated(unsafe) static var variant = ProcessInfo.processInfo.environment["MUX_HOSTS"] ?? ""
    static var on: Bool { !variant.isEmpty && variant != "0" }
    static var kvm: Bool { variant != "nokvm" }
    static let here = "desk"
    static let gib = 1_073_741_824.0

    nonisolated(unsafe) static var hosts: [String: [[String: JSON]]] = [
        here: [
            host("lab", kind: "vm", state: "running", cpus: 4, memory: 8, disk: 40, used: 12.4, linked: true),
            host("quick", kind: "microvm", state: "stopped", cpus: 2, memory: 2, disk: 20, used: 1.3, linked: false),
        ]
    ]
    nonisolated(unsafe) static var jobs: [String: [[String: JSON]]] = [:]
    nonisolated(unsafe) static var nextJob = 1
    /// The frame being answered names no `at`.
    nonisolated(unsafe) static var relayed = true
    nonisolated(unsafe) static var seeded = false

    static func host(_ name: String, kind: String, state: String, cpus: Int, memory: Double, disk: Double, used: Double, linked: Bool) -> [String: JSON] {
        [
            "name": .string(name), "kind": .string(kind), "state": .string(state), "cpus": .number(Double(cpus)),
            "memory": .number(memory * gib), "disk": .number(disk * gib), "disk_used": .number((used * gib).rounded()),
            "worker_id": linked ? .string("w-\(name)") : .null, "linked": .bool(linked),
        ]
    }

    static let defaults: JSON = ["cpus": 2, "memory": "2g", "disk": "20G"]
    static let budget: JSON = ["used": .number(13.7 * gib), "total": .number(40 * gib), "free": .number(26.3 * gib)]

    static func options(_ worker: String) -> JSON {
        let able = kvm && worker == here
        let reason: JSON = able ? .null : "no /dev/kvm"
        func kind(_ name: String) -> JSON {
            var fields: [String: JSON] = ["kind": .string(name), "available": .bool(able), "defaults": defaults]
            if !able { fields["reason"] = reason }
            return .object(fields)
        }
        return ["worker": .string(worker), "kinds": [kind("vm"), kind("microvm")], "budget": budget, "can_enroll": true]
    }

    static var runtimes: JSON {
        func runtime(_ name: String, _ kind: String) -> JSON {
            var fields: [String: JSON] = ["runtime": .string(name), "kind": .string(kind), "available": .bool(kvm), "default": false, "defaults": defaults]
            if !kvm { fields["reason"] = "no /dev/kvm" }
            return .object(fields)
        }
        return [
            "runtimes": [["runtime": "podman", "kind": "container", "available": true, "default": true], runtime("vm", "vm"), runtime("microvm", "microvm")],
            "budget": budget,
        ]
    }

    /// Answers `hosts`, `projects runtimes`, and `jobs list {at}`; false for any other frame.
    static func handle(_ frame: JSON, _ socket: MockSocket) -> Bool {
        guard on, let type = frame["type"].string, let action = frame["action"].string else { return false }
        let args = frame["args"]
        // Seeded as the page first reads vm's hosts, so its job is still running then.
        if variant == "remote" && !seeded && type == "hosts" && args["at"].string == "vm" {
            seeded = true
            hosts["vm"] = [host("edge", kind: "microvm", state: "busy", cpus: 2, memory: 2, disk: 20, used: 1.1, linked: false)]
            relayed = false
            _ = job(socket, at: "vm", kind: "host_start", target: "edge", steps: ["start", "linked"], seconds: 15) {
                change("vm", "edge") { $0["state"] = "running"; $0["linked"] = true }
            }
        }
        let at = args["at"].string ?? here
        relayed = args["at"].string == nil
        switch (type, action) {
        case ("projects", "runtimes"): reply(socket, frame, ok: runtimes)
        case ("jobs", "list") where args["at"].string != nil:
            reply(socket, frame, ok: ["jobs": .array((jobs[at] ?? []).map(MockSharing.labelled))])
        case ("hosts", "options"): reply(socket, frame, ok: options(at))
        case ("hosts", "list"):
            reply(socket, frame, ok: ["worker": .string(at), "hosts": .array((hosts[at] ?? []).map(JSON.object))])
        case ("hosts", "create"):
            guard let name = args["name"].string, let kind = args["kind"].string else { return fail(socket, frame, "invalid", "Missing name") }
            guard options(at)["kinds"].array?.contains(where: { $0["kind"].string == kind && $0["available"].bool == true }) == true else {
                return fail(socket, frame, "invalid", "\(kind) can't run on \(at): no /dev/kvm")
            }
            if hosts[at, default: []].contains(where: { $0["name"]?.string == name }) {
                return fail(socket, frame, "exists", "\(name) is already a host")
            }
            let size = args["size"]
            let memory = size["memory"].string.flatMap(VmSize.bytes).map(Double.init) ?? 2 * gib
            let disk = size["disk"].string.flatMap(VmSize.bytes).map(Double.init) ?? 20 * gib
            var made = host(name, kind: kind, state: "creating", cpus: size["cpus"].int ?? 2, memory: memory / gib, disk: disk / gib, used: 0, linked: false)
            made["state"] = "creating"
            hosts[at, default: []].append(made)
            let id = job(socket, at: at, kind: "host_create", target: name, steps: ["image", "disks", "boot", "enroll", "linked"]) {
                change(at, name) {
                    $0["state"] = "running"
                    $0["linked"] = true
                    $0["worker_id"] = .string("w-\(name)")
                    $0["disk_used"] = .number(1.2 * gib)
                }
            }
            reply(socket, frame, ok: ["job": ["id": .string(id)]])
        case ("hosts", "start"), ("hosts", "stop"), ("hosts", "update"), ("hosts", "destroy"):
            guard let name = args["name"].string, hosts[at, default: []].contains(where: { $0["name"]?.string == name }) else {
                return fail(socket, frame, "unknown", "No host \(args["name"].string ?? "") here")
            }
            if action == "destroy" && variant == "busy" && name == "lab" {
                return fail(socket, frame, "host_busy", "host_busy: agents run on lab: Fix login, Review the cache PR. Stop them first")
            }
            let steps: [String: [String]] = [
                "start": ["start", "linked"], "stop": ["stop"], "update": ["image", "stop", "update", "start"], "destroy": ["leave", "destroy", "forget"],
            ]
            change(at, name) { $0["state"] = "busy" }
            let id = job(socket, at: at, kind: "host_\(action)", target: name, steps: steps[action] ?? []) {
                switch action {
                case "destroy": hosts[at]?.removeAll { $0["name"]?.string == name }
                case "stop": change(at, name) { $0["state"] = "stopped"; $0["linked"] = false }
                default: change(at, name) { $0["state"] = "running"; $0["linked"] = true }
                }
            }
            reply(socket, frame, ok: ["job": ["id": .string(id)]])
        default: return false
        }
        return true
    }

    static func change(_ at: String, _ name: String, _ edit: (inout [String: JSON]) -> Void) {
        guard let index = hosts[at]?.firstIndex(where: { $0["name"]?.string == name }) else { return }
        edit(&hosts[at]![index])
    }

    /// A host job whose steps take `MockSharing.stepSeconds` each.
    static func job(
        _ socket: MockSocket, at: String, kind: String, target: String, steps: [String], seconds: Double = MockSharing.stepSeconds,
        done: @escaping () -> Void
    ) -> String {
        // The worker the app is relayed through reports in its `jobs` events.
        if relayed { return MockSharing.shared.startJob(socket, kind: kind, person: nil, target: target, steps: steps, done: done) }
        let id = "host-job-\(nextJob)"
        nextJob += 1
        let failAt = MockSharing.shared.failStep
        MockSharing.shared.failStep = nil
        jobs[at, default: []].insert(
            [
                "id": .string(id), "kind": .string(kind), "target": .string(target), "step": .null,
                "steps": .array(steps.map(JSON.string)), "state": "running",
                "started_ms": .number((Date().timeIntervalSince1970 * 1000).rounded()),
            ], at: 0)
        Task { @MainActor in
            for (index, step) in steps.enumerated() {
                try? await Task.sleep(nanoseconds: UInt64(seconds * 1_000_000_000))
                guard let row = jobs[at]?.firstIndex(where: { $0["id"]?.string == id }) else { return }
                jobs[at]![row]["step"] = .string(step)
                let now = JSON.number((Date().timeIntervalSince1970 * 1000).rounded())
                if failAt == step {
                    jobs[at]![row]["state"] = "failed"
                    jobs[at]![row]["error"] = .string("\(step): exit status 1\nthe command failed")
                    jobs[at]![row]["ended_ms"] = now
                    return
                }
                if index == steps.count - 1 {
                    jobs[at]![row]["state"] = "done"
                    jobs[at]![row]["ended_ms"] = now
                    done()
                }
            }
        }
        return id
    }

    static func reply(_ socket: MockSocket, _ frame: JSON, ok value: JSON) {
        send(socket, frame, ["ok": true, "value": value])
    }

    @discardableResult
    static func fail(_ socket: MockSocket, _ frame: JSON, _ reason: String, _ message: String) -> Bool {
        send(socket, frame, ["ok": false, "uncertain": false, "reason": .string(reason), "message": .string(message)])
        return true
    }

    private static func send(_ socket: MockSocket, _ frame: JSON, _ body: [String: JSON]) {
        var out: [String: JSON] = ["type": .string("\(frame["type"].string ?? "")_result"), "request": frame["request"]]
        if let action = frame["action"].string { out["action"] = .string(action) }
        for (key, value) in body { out[key] = value }
        Task { @MainActor in
            try? await Task.sleep(nanoseconds: 200_000_000)
            socket.push(.object(out))
        }
    }
}

#endif
