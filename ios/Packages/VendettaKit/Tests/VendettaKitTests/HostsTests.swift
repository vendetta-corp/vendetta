import Foundation
import XCTest

@testable import VendettaKit

/// Hosts made as VMs and a new sandbox project's runtime (docs/app-protocol.md "Hosts").
final class HostsTests: XCTestCase {
    private func json(_ text: String) -> JSON { try! JSON.parse(text) }

    /// Sizes read as the worker writes them, and only the changed ones go back.
    func testVmSizesReadAndSendOnlyWhatChanged() {
        XCTAssertEqual(VmSize.bytes("4g"), 4 * 1_073_741_824)
        XCTAssertEqual(VmSize.bytes("40G"), 40 * 1_073_741_824)
        XCTAssertEqual(VmSize.bytes("512m"), 512 * 1_048_576)
        XCTAssertEqual(VmSize.bytes("2GiB"), 2 * 1_073_741_824)
        XCTAssertEqual(VmSize.bytes("1T"), 1_099_511_627_776)
        XCTAssertNil(VmSize.bytes("lots"))
        let defaults = VmSize(cpus: 2, memory: "2g", disk: "20G")
        XCTAssertEqual(defaults.memoryGB, 2)
        XCTAssertEqual(defaults.diskGB, 20)
        XCTAssertTrue(VmSize.chosen(cpus: 2, memoryGB: 2, diskGB: 20, defaults: defaults).isEmpty)
        let changed = VmSize.chosen(cpus: 4, memoryGB: 2, diskGB: 40, defaults: defaults)
        XCTAssertEqual(changed, VmSize(cpus: 4, memory: nil, disk: "40G"))
        XCTAssertEqual(changed.json, ["cpus": 4, "disk": "40G"])
    }

    func testBytesInWords() {
        XCTAssertEqual(vmBytes(4 * 1_073_741_824), "4 GB")
        XCTAssertEqual(vmBytes(UInt64(12.4 * 1_073_741_824)), "12.4 GB")
        XCTAssertEqual(vmBytes(512 * 1_048_576), "512 MB")
        XCTAssertEqual(VmBudget(used: 14 * 1_073_741_824, total: 40 * 1_073_741_824, free: 0).line, "VM folder: 14 GB of 40 GB used")
        XCTAssertNil(VmBudget().line)
    }

    /// The runtimes a project chooses from: those that run, starting on the default; the rest say why.
    func testRuntimesOfferWhatRunsAndSayWhyNot() {
        let runtimes = SandboxRuntimes(json: json("""
            {"runtimes": [
              {"runtime": "podman", "kind": "container", "available": true, "default": true},
              {"runtime": "vm", "kind": "vm", "available": true, "default": false, "defaults": {"cpus": 2, "memory": "2g", "disk": "20G"}},
              {"runtime": "microvm", "kind": "microvm", "available": false, "reason": "cloud-hypervisor is not installed", "default": false,
               "defaults": {"cpus": 2, "memory": "2g", "disk": "20G"}}],
             "budget": {"used": 0, "total": 42949672960, "free": 42949672960}}
            """))
        XCTAssertTrue(runtimes.offersVMs)
        XCTAssertEqual(runtimes.available.map(\.name), ["Container", "VM"])
        XCTAssertEqual(runtimes.initial?.runtime, "podman")
        XCTAssertEqual(runtimes.available[1].defaults?.diskGB, 20)
        XCTAssertNil(runtimes.available[0].defaults)
        XCTAssertEqual(
            runtimes.unavailable.map { SandboxRuntimes.whyNot($0) }, ["Micro VM can't run here: cloud-hypervisor is not installed."])
        XCTAssertFalse(SandboxRuntimes(json: json(#"{"runtimes": [{"runtime": "podman", "kind": "container", "available": true, "default": true}]}"#)).offersVMs)
    }

    /// A project on a VM runtime sends it and only the sizes changed.
    func testANewProjectSendsItsRuntimeAndSize() {
        XCTAssertEqual(
            SharingRequest.createProject(
                person: nil, from: .new("pantry"), makeGit: false, runtime: "microvm", size: VmSize(cpus: 4)
            ).fields["args"],
            ["from": ["new": "pantry"], "runtime": "microvm", "size": ["cpus": 4]])
        XCTAssertEqual(
            SharingRequest.createProject(person: nil, from: .new("pantry"), makeGit: false, runtime: "podman", size: VmSize()).fields["args"],
            ["from": ["new": "pantry"], "runtime": "podman"])
        XCTAssertEqual(SharingRequest.runtimes.fields, ["type": "projects", "action": "runtimes"])
    }

    /// Host requests name another worker by `at`, and none for the one relayed through.
    func testHostRequestsNameTheirWorker() {
        XCTAssertEqual(SharingRequest.hostOptions(at: nil).fields, ["type": "hosts", "action": "options"])
        XCTAssertEqual(SharingRequest.hostList(at: "vm").fields, ["type": "hosts", "action": "list", "args": ["at": "vm"]])
        XCTAssertEqual(
            SharingRequest.hostCreate(name: "lab", kind: "vm", size: VmSize(memory: "8g"), tags: ["gpu"], at: "desk").fields,
            ["type": "hosts", "action": "create", "args": ["name": "lab", "kind": "vm", "size": ["memory": "8g"], "tags": ["gpu"], "at": "desk"]])
        XCTAssertEqual(
            SharingRequest.hostCreate(name: "lab", kind: "microvm", size: VmSize(), tags: [], at: nil).fields["args"],
            ["name": "lab", "kind": "microvm"])
        XCTAssertEqual(SharingRequest.host("destroy", name: "lab", at: nil).fields, ["type": "hosts", "action": "destroy", "args": ["name": "lab"]])
        XCTAssertEqual(SharingRequest.jobsAt("vm").fields, ["type": "jobs", "action": "list", "args": ["at": "vm"]])
        XCTAssertTrue(RequestRetry.isRead(kind: "hosts", action: "list"))
        XCTAssertFalse(RequestRetry.isRead(kind: "hosts", action: "destroy"))
    }

    /// A worker makes hosts only with a kind that runs and a coordinator to join; else it says why.
    func testHostOptionsSayWhyAWorkerMakesNone() {
        let able = HostOptions(json: json("""
            {"worker": "desk", "kinds": [{"kind": "vm", "available": true, "defaults": {"cpus": 2, "memory": "2g", "disk": "20G"}},
              {"kind": "microvm", "available": false, "reason": "no passt", "defaults": {"cpus": 2, "memory": "2g", "disk": "20G"}}],
             "budget": {"used": 0, "total": 0, "free": 0}, "can_enroll": true}
            """))
        XCTAssertEqual(able.worker, "desk")
        XCTAssertEqual(able.available.map(\.name), ["VM"])
        XCTAssertNil(able.whyNone)
        var unjoined = able
        unjoined.canEnroll = false
        XCTAssertFalse(unjoined.makesHosts)
        XCTAssertEqual(unjoined.whyNone, "Makes no hosts: not joined to a coordinator.")
        let none = HostOptions(json: json(#"{"kinds": [{"kind": "vm", "available": false, "reason": "no /dev/kvm."}], "can_enroll": true}"#))
        XCTAssertEqual(none.whyNone, "Makes no hosts: no /dev/kvm.")
    }

    func testMadeHostsInWords() {
        let hosts = MadeHost.list(
            json("""
                {"worker": "desk", "hosts": [
                  {"name": "quick", "kind": "microvm", "state": "stopped", "cpus": 1, "memory": 2147483648, "disk": 21474836480, "disk_used": 0, "linked": false},
                  {"name": "lab", "kind": "vm", "state": "running", "cpus": 4, "memory": 8589934592, "disk": 42949672960,
                   "disk_used": 13314398617, "worker_id": "w1", "linked": true}]}
                """), parent: nil)
        XCTAssertEqual(hosts.map(\.name), ["lab", "quick"])
        XCTAssertEqual(hosts[0].parent, "desk")
        XCTAssertEqual(hosts[0].sizes, "4 CPUs · 8 GB · 40 GB")
        XCTAssertEqual(hosts[0].diskUse, "12.4 GB of 40 GB")
        XCTAssertEqual(hosts[1].sizes, "1 CPU · 2 GB · 20 GB")
        XCTAssertEqual(hosts[1].kindName, "Micro VM")
        XCTAssertEqual(hosts[1].stateName, "Stopped")
        XCTAssertTrue(hosts[1].canStart)
        XCTAssertFalse(hosts[1].canStop)
        XCTAssertTrue(hosts[0].canStop)
        XCTAssertFalse(MadeHost(name: "x", kind: "vm", state: "busy").canChange)
    }

    func testHostNamesAndTags() {
        XCTAssertEqual(hostName(" Lab-2 "), "lab-2")
        XCTAssertNil(hostName("lab_2"))
        XCTAssertNil(hostName("-lab"))
        XCTAssertNil(hostName(""))
        XCTAssertEqual(hostTags("gpu, lab  gpu,,fast"), ["gpu", "lab", "fast"])
    }

    /// A refused Destroy names the agents that run there.
    func testABusyRefusalNamesItsAgents() {
        XCTAssertEqual(
            hostBusyAgents("host_busy: agents run on lab: Fix login, Review the cache PR. Stop them first"),
            ["Fix login", "Review the cache PR"])
        XCTAssertEqual(hostBusyAgents("agents run on lab: Fix login"), ["Fix login"])
        XCTAssertNil(hostBusyAgents("host_busy: lab is being changed now"))
    }

    /// Host jobs reread the hosts as they start and end.
    func testHostJobsChange() {
        func job(_ kind: WireJobKind, _ state: WireJobState) -> WireJob {
            WireJob(
                id: "j1", kind: kind, person: nil, target: "lab", step: nil, steps: [], labels: nil, step_label: nil, state: state,
                error: nil, started_ms: 1, ended_ms: nil, title: nil, connect: nil)
        }
        XCTAssertTrue(Jobs([job(.hostCreate, .running)]).hostJobsChanged(since: Jobs()))
        XCTAssertFalse(Jobs([job(.hostCreate, .running)]).hostJobsChanged(since: Jobs([job(.hostCreate, .running)])))
        XCTAssertTrue(Jobs([job(.hostDestroy, .done)]).hostJobsChanged(since: Jobs([job(.hostDestroy, .running)])))
        XCTAssertFalse(Jobs([job(.projectCreate, .running)]).hostJobsChanged(since: Jobs()))
        XCTAssertEqual(Jobs([job(.hostStop, .done)]).host("lab")?.kind, .hostStop)
        let decoded = Jobs(json: json(#"{"jobs": [{"id": "j", "kind": "host_update", "target": "lab", "steps": ["image"], "state": "running", "started_ms": 1}]}"#))
        XCTAssertEqual(decoded.all.first?.kind, .hostUpdate)
    }

    /// `hosts` requests settle by their `hosts_result`, refusals with their reason.
    func testHostsResultsSettleTheirRequest() throws {
        var state = ChatState()
        let listed = state.apply(["type": "hosts_result", "request": "r1", "action": "list", "ok": true, "value": ["hosts": [], "worker": "desk"]])
        guard case .result(let result) = try XCTUnwrap(listed.first) else { return XCTFail("no result") }
        XCTAssertEqual(result.request, "r1")
        XCTAssertEqual(result.value["worker"], "desk")
        let refused = state.apply([
            "type": "hosts_result", "request": "r2", "action": "destroy", "ok": false, "reason": "host_busy",
            "message": "host_busy: agents run on lab: Fix login. Stop them first",
        ])
        guard case .result(let refusal) = try XCTUnwrap(refused.first) else { return XCTFail("no result") }
        XCTAssertFalse(refusal.ok)
        XCTAssertEqual(refusal.refusal, .hostBusy)
    }
}
