// The mock's VMs (docs/app-protocol.md "Hosts", `projects runtimes`): this worker
// makes VMs but no micro VMs (no writable /dev/kvm); it made lab, a running VM
// whose agents Fix login and Review PR run (so Destroy is refused host_busy), and
// tiny, a stopped micro VM. With `/fleet?on`, the app is relayed through desk and
// worker vm makes both kinds and made none; `at` names it. Jobs on vm are read
// with `jobs list {at}`, never in `jobs` events. Part of the sharing world.
//   /hosts?at=vm&add=NAME        worker vm made a stopped VM NAME
//   /hosts?at=vm&name=NAME&act=start|stop|update|destroy[&step=MS]
//                                another device acts on it: its job runs there, each step MS long

type J = any;
const G = 1024 ** 3;

export interface HostsDeps {
  startJob(kind: string, target: string, steps: string[], done?: (job: J) => void, at?: string, stepMs?: number): J;
  /** A fleet worker's link by name, undefined for none. */
  worker(name: string): string | undefined;
  /** The worker the app is relayed through; none without a fleet. */
  relay(): string | undefined;
}

type Answer = { ok: true; value: J } | { ok: false; reason: string; message: string };

const CREATE = ["image", "disks", "boot", "enroll", "linked"];
const STEPS: Record<string, string[]> = { start: ["start", "linked"], stop: ["stop"], update: ["image", "stop", "update", "start"], destroy: ["leave", "destroy", "forget"] };

export function createHosts(d: HostsDeps) {
  let made: Record<string, J[]> = {};
  const busy: Record<string, string[]> = {};
  /** Each step's time of the next job started from `/hosts`. */
  let stepMs: number | undefined;

  function reset() {
    made = {
      "": [
        { name: "lab", kind: "vm", state: "running", cpus: 2, memory: 4 * G, disk: 40 * G, disk_used: 12.1 * G, worker_id: "aa11bb22cc33dd44", linked: true },
        { name: "tiny", kind: "microvm", state: "stopped", cpus: 1, memory: 1 * G, disk: 10 * G, disk_used: 1.4 * G, worker_id: "ee55ff6677889900", linked: false },
      ],
      vm: [],
    };
    for (const key of Object.keys(busy)) delete busy[key];
    busy.lab = ["Fix login", "Review PR"];
  }
  reset();

  const options = (at: string) =>
    at === "vm"
      ? { kinds: [{ kind: "vm", available: true, defaults: { cpus: 4, memory: "8g", disk: "60G" } }, { kind: "microvm", available: true, defaults: { cpus: 2, memory: "2g", disk: "20G" } }], budget: { used: 0, total: 200 * G, free: 200 * G }, can_enroll: true }
      : { kinds: [{ kind: "vm", available: true, defaults: { cpus: 2, memory: "4g", disk: "30G" } }, { kind: "microvm", available: false, reason: "no writable /dev/kvm", defaults: { cpus: 1, memory: "1g", disk: "10G" } }], budget: { used: 14 * G, total: 40 * G, free: 26 * G }, can_enroll: true };

  /** `projects runtimes`, as this worker's `sandbox_runtimes`. */
  const runtimes = () => ({
    runtimes: [
      { runtime: "podman", kind: "container", available: true, default: true },
      { runtime: "vm", kind: "vm", available: true, default: false, defaults: { cpus: 2, memory: "4g", disk: "30G" } },
      { runtime: "microvm", kind: "microvm", available: false, reason: "no writable /dev/kvm", default: false, defaults: { cpus: 1, memory: "1g", disk: "10G" } },
    ],
    budget: options("").budget,
  });

  const sizeBytes = (text: string | undefined, fallback: string) => {
    const m = /^(\d+)([gmt])?$/i.exec(text ?? fallback) ?? /^(\d+)([gmt])?$/i.exec(fallback)!;
    return Number(m[1]) * ({ m: 1 / 1024, g: 1, t: 1024 } as Record<string, number>)[(m[2] ?? "g").toLowerCase()] * G;
  };

  function handle(action: string, args: J): Answer {
    const relay = d.relay();
    // As the plugin: an `at` naming the relayed-through worker is this one.
    const at: string = args.at && args.at !== relay ? String(args.at) : "";
    if (at) {
      const link = d.worker(at);
      if (!link) return { ok: false, reason: "invalid", message: `No worker ${at} in the fleet` };
      if (link !== "linked") return { ok: false, reason: "worker_unreachable", message: `${at} does not answer now` };
    }
    const answered = at || relay;
    const list = (made[at] ??= []);
    const host = list.find((h) => h.name === args.name);
    const job = (kind: string, steps: string[], during: string, after: (h: J) => void) => {
      if (!host) return { ok: false as const, reason: "invalid", message: `No host ${args.name} made here` };
      if (["creating", "updating", "busy"].includes(host.state)) return { ok: false as const, reason: "host_busy", message: `${host.name} is being changed now` };
      host.state = during;
      const started = d.startJob(kind, host.name, steps, () => after(host), at || undefined, stepMs);
      stepMs = undefined;
      return { ok: true as const, value: { job: started } };
    };
    switch (action) {
      case "options":
        return { ok: true, value: { ...options(at), ...(answered ? { worker: answered } : {}) } };
      case "list":
        return { ok: true, value: { hosts: list.map((h) => ({ ...h })), ...(answered ? { worker: answered } : {}) } };
      case "create": {
        const name = String(args.name ?? "");
        if (!/^[a-z0-9-]+$/.test(name)) return { ok: false, reason: "invalid", message: "A host's name takes a-z, 0-9 and -" };
        if (list.some((h) => h.name === name)) return { ok: false, reason: "invalid", message: `${name} is already a host` };
        const kind = options(at).kinds.find((k) => k.kind === args.kind);
        if (!kind?.available) return { ok: false, reason: "invalid", message: `${args.kind} can't be made here` };
        const size = args.size ?? {};
        const entry = { name, kind: kind.kind, state: "creating", cpus: size.cpus ?? kind.defaults.cpus, memory: sizeBytes(size.memory, kind.defaults.memory), disk: sizeBytes(size.disk, kind.defaults.disk), disk_used: 0.9 * G, linked: false };
        list.push(entry);
        const started = d.startJob("host_create", name, CREATE, () => Object.assign(entry, { state: "running", linked: true, worker_id: `w-${name}`, disk_used: 2.3 * G }), at || undefined);
        return { ok: true, value: { job: started } };
      }
      case "start":
        return job("host_start", STEPS.start, "busy", (h) => Object.assign(h, { state: "running", linked: true }));
      case "stop":
        return job("host_stop", STEPS.stop, "busy", (h) => Object.assign(h, { state: "stopped", linked: false }));
      case "update": {
        const wasRunning = host?.state === "running";
        return job("host_update", wasRunning ? STEPS.update : STEPS.update.filter((s) => s !== "stop" && s !== "start"), "updating", (h) => Object.assign(h, { state: wasRunning ? "running" : "stopped" }));
      }
      case "destroy": {
        const agents = !at && host ? busy[host.name] : undefined;
        if (agents?.length) return { ok: false, reason: "host_busy", message: `agents run on ${host.name}: ${agents.join(", ")}. Stop them first` };
        return job("host_destroy", STEPS.destroy, "busy", (h) => {
          made[at] = (made[at] ?? []).filter((x) => x !== h);
        });
      }
      default:
        return { ok: false, reason: "invalid", message: "Unsupported hosts action" };
    }
  }

  /** `/hosts`: hosts made and acted on elsewhere, as another device or the CLI does. */
  function route(url: URL): Response | undefined {
    if (url.pathname !== "/hosts") return undefined;
    const q = (name: string) => url.searchParams.get(name) ?? "";
    const at = q("at") === d.relay() ? "" : q("at");
    if (q("add")) (made[at] ??= []).push({ name: q("add"), kind: "vm", state: "stopped", cpus: 2, memory: 4 * G, disk: 30 * G, disk_used: 1.8 * G, worker_id: `w-${q("add")}`, linked: false });
    if (q("act")) {
      stepMs = Number(q("step")) || undefined;
      const answer = handle(q("act"), { name: q("name"), ...(q("at") ? { at: q("at") } : {}) });
      return Response.json(answer, { status: answer.ok ? 200 : 409 });
    }
    return Response.json({ hosts: made[at] ?? [] });
  }

  return { reset, handle, runtimes, route };
}
