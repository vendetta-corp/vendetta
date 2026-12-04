import { describe, expect, test } from "vitest";
import { budgetLine, busyAgents, cannotRun, changedSize, gb, makesNone, parseHostOptions, parseHosts, parseRuntimes, parseTags, sizeGb, sizesLine, startSizes, validHostName } from "./hosts";

const G = 1024 ** 3;

describe("hosts", () => {
  test("runtimes keep the kinds this client knows, with why one cannot run", () => {
    const parsed = parseRuntimes({
      runtimes: [
        { runtime: "podman", kind: "container", available: true, default: true },
        { runtime: "vm", kind: "vm", available: true, default: false, defaults: { cpus: 2, memory: "4g", disk: "30G" } },
        { runtime: "microvm", kind: "microvm", available: false, reason: "no writable /dev/kvm", default: false },
        { runtime: "k8s", kind: "pod", available: true, default: false },
      ],
      budget: { used: 14 * G, total: 40 * G, free: 26 * G },
    });
    expect(parsed.runtimes.map((r) => r.runtime)).toEqual(["podman", "vm", "microvm"]);
    expect(parsed.runtimes[1].defaults).toEqual({ cpus: 2, memory: "4g", disk: "30G" });
    expect(cannotRun(parsed.runtimes[2])).toBe("Micro VM can't run here: no writable /dev/kvm.");
    expect(budgetLine(parsed.budget)).toBe("VM folder: 14 GB of 40 GB used");
  });

  test("options say which worker answered and why it makes none", () => {
    const options = parseHostOptions({ worker: "lab", kinds: [{ kind: "vm", available: false, reason: "no passt", defaults: {} }, { kind: "microvm", available: false, reason: "no KVM", defaults: {} }], budget: {}, can_enroll: true });
    expect(options.worker).toBe("lab");
    expect(makesNone(options)).toBe("no passt");
    expect(makesNone({ ...options, canEnroll: false })).toBe("not joined to a coordinator");
    expect(makesNone({ ...options, kinds: [{ kind: "vm", available: true, defaults: {} }] })).toBeUndefined();
  });

  test("a host's sizes and an unknown state", () => {
    const { worker, hosts } = parseHosts({ hosts: [{ name: "box", kind: "vm", state: "sleeping", cpus: 2, memory: 4 * G, disk: 40 * G, disk_used: 12.1 * G, linked: true }] });
    expect(worker).toBeUndefined();
    expect(hosts[0].state).toBe("missing");
    expect(sizesLine(hosts[0])).toBe("2 CPUs · 4 GB · 40 GB");
    expect(gb(hosts[0].diskUsed)).toBe("12.1 GB");
    expect(gb(120 * G)).toBe("120 GB");
  });

  test("sizes start at the defaults and send only what changed", () => {
    expect(sizeGb("4g")).toBe(4);
    expect(sizeGb("512M")).toBe(0.5);
    expect(sizeGb("1T")).toBe(1024);
    expect(sizeGb("lots")).toBeUndefined();
    const defaults = { cpus: 2, memory: "4g", disk: "30G" };
    expect(startSizes(defaults)).toEqual({ cpus: 2, memory: 4, disk: 30 });
    expect(changedSize({ cpus: 2, memory: 4, disk: 30 }, defaults)).toEqual({});
    expect(changedSize({ cpus: 4, memory: 8, disk: 30 }, defaults)).toEqual({ cpus: 4, memory: "8g" });
  });

  test("names, tags, and the agents a busy refusal names", () => {
    expect(validHostName("lab-2")).toBe(true);
    expect(validHostName("Lab")).toBe(false);
    expect(parseTags("gpu, big  gpu")).toEqual(["gpu", "big"]);
    expect(busyAgents("agents run on lab: Fix login, Review PR. Stop them first", "lab")).toEqual(["Fix login", "Review PR"]);
    expect(busyAgents("lab is being changed now", "lab")).toBeUndefined();
  });
});
