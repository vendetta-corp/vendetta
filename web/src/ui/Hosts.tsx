// Hosts made as VMs (Settings → Fleet → Hosts; docs/hosts.md): each fleet
// worker's, New host, and a made host's page with its actions. Desktop shows
// the list beside the open host; a phone, one at a time. iOS is the reference.
import { ChevronRight, Plus, RefreshCw, Server } from "lucide-react";
import { useEffect, useState } from "react";
import { type Host, type HostKind, KIND_WORDS, STATE_WORDS, type Sizes, type WorkerHosts, budgetLine, busyAgents, canMake, changedSize, gb, makesNone, parseTags, sizesLine, startSizes, validHostName } from "../kit/hosts";
import { jobTitle, type Job } from "../kit/sharing";
import { type RequestOutcome, store, useApp } from "../model/store";
import { Button, type Confirmation, ConfirmDialog, Dialog, Empty, SectionLabel, SkeletonRows, Spinner, cx } from "./common";
import { JobProgress, jobId } from "./Sharing";
import { SizeSteppers } from "./VmSizes";
import { useNarrow } from "./People";

const NO_WORKERS: readonly WorkerHosts[] = [];

/** A worker's section title: its name, or `This worker` for the only one. */
const workerTitle = (entry: WorkerHosts) => entry.worker ?? "This worker";

/** The route key of a worker's section: `""` for the relayed-through one, the first. */
const routeWorker = (index: number, entry: WorkerHosts) => (index === 0 ? "" : (entry.worker ?? ""));

const openHost = (worker: string, host?: string) => store.show(host ? { kind: "hosts", worker, host } : { kind: "hosts" });

/** A job on a host: this worker's from `jobs` events, another's as last polled. */
function useHostJob(id: string | undefined): Job | undefined {
  const local = useApp((s) => (id ? s.state.jobs?.find((j) => j.id === id) : undefined));
  const remote = useApp((s) => (id ? s.remoteJobs[id] : undefined));
  // Another worker's, as polled, over the copy its request's answer left among this one's.
  return remote ?? local;
}

/** The newest job running on a host, of kind `host_*`. */
function useRunningJob(name: string, at: string | undefined): Job | undefined {
  const local = useApp((s) => (at ? undefined : s.state.jobs?.find((j) => j.kind.startsWith("host_") && j.target === name && j.state === "running")));
  const remote = useApp((s) => (at ? Object.values(s.remoteJobs).find((j) => j.kind.startsWith("host_") && j.target === name && j.state === "running") : undefined));
  return local ?? remote;
}

/** Reads every worker's hosts on open, when online again, and when a host job here ends. */
function useHosts() {
  const online = useApp((s) => s.link.kind === "online");
  const ended = useApp((s) => (s.state.jobs ?? []).filter((j) => j.kind.startsWith("host_") && j.state !== "running").map((j) => j.id).join(","));
  const running = useApp((s) => (s.state.jobs ?? []).filter((j) => j.kind.startsWith("host_") && j.state === "running").map((j) => `${j.id}:${j.step ?? ""}`).join(","));
  useEffect(() => {
    if (online) void store.refreshHosts();
  }, [online, ended, running]);
}

export function HostsScreen({ worker, host }: { worker?: string; host?: string }) {
  useHosts();
  const narrow = useNarrow();
  const workers = useApp((s) => s.hostWorkers) ?? NO_WORKERS;
  const loading = useApp((s) => s.hostsLoading);
  const [making, setMaking] = useState(false);
  const makers = workers.filter((w) => canMake(w.options));
  const open = host !== undefined;
  return (
    <main className="screen" aria-label="Hosts">
      <header className="screen__head">
        <h1>{narrow && open ? host : "Hosts"}</h1>
        <span className="screen__spacer" />
        {(!narrow || !open) && (
          <>
            <Button size="sm" icon={<RefreshCw size={14} />} busy={loading} onClick={() => void store.refreshHosts()} label="Refresh" />
            <Button size="sm" variant="primary" icon={<Plus size={14} />} disabled={makers.length === 0} onClick={() => setMaking(true)} id="hosts-new">
              New host
            </Button>
          </>
        )}
      </header>
      <div className={cx("screen__body", !narrow && "screen__body--split people-split")}>
        {(!narrow || !open) && (
          <div className="people-split__list">
            <HostList workers={workers} loading={loading} selected={open ? { worker: worker ?? "", host } : undefined} />
          </div>
        )}
        {(!narrow || open) && (
          <div className="people-split__detail">
            {open ? (
              <HostPage worker={worker ?? ""} name={host} />
            ) : (
              !narrow &&
              workers.length > 0 && (
                <Empty icon={<Server size={22} />} title="Choose a host">
                  Its state, sizes, and actions show here.
                </Empty>
              )
            )}
          </div>
        )}
      </div>
      {making && <NewHostDialog workers={makers} onClose={() => setMaking(false)} />}
    </main>
  );
}

function HostList({ workers, loading, selected }: { workers: readonly WorkerHosts[]; loading: boolean; selected?: { worker: string; host: string } }) {
  if (workers.length === 0) return loading ? <SkeletonRows count={3} label="Loading hosts" /> : <Empty title="No hosts">Hosts made here show once Vendetta answers.</Empty>;
  return (
    <nav className="people-list" aria-label="Hosts">
      {workers.map((entry, index) => {
        const key = routeWorker(index, entry);
        const none = entry.options ? makesNone(entry.options) : undefined;
        return (
          <section key={key || "_"} className="hosts-section" aria-label={workerTitle(entry)}>
            <SectionLabel title={workerTitle(entry)} as="h2">
              <span className={cx("small", entry.linked ? "muted" : "tone-alarm-text")}>{entry.linked ? "Linked" : "Not linked"}</span>
            </SectionLabel>
            {entry.error !== undefined ? (
              <p className="hosts-note">Can’t reach {workerTitle(entry)} now.</p>
            ) : (
              <>
                {entry.hosts.map((h) => (
                  <HostRow key={h.name} host={h} current={selected?.worker === key && selected.host === h.name} onClick={() => openHost(key, h.name)} />
                ))}
                {entry.hosts.length === 0 && <p className="hosts-note">{none ? `Makes no hosts: ${none}.` : "None made here."}</p>}
                {entry.hosts.length > 0 && none && <p className="hosts-note">Makes no more: {none}.</p>}
              </>
            )}
          </section>
        );
      })}
    </nav>
  );
}

function HostRow({ host, current, onClick }: { host: Host; current: boolean; onClick: () => void }) {
  return (
    <button type="button" className={cx("people-row", current && "is-current")} aria-current={current ? "page" : undefined} onClick={onClick} id={`host-row-${host.name}`} aria-label={host.name}>
      <span className="people-mark">
        <Server size={16} aria-hidden />
      </span>
      <span className="people-row__main">
        <span className="people-row__title">{host.name}</span>
        <span className="people-row__sub">
          {KIND_WORDS[host.kind]} · {STATE_WORDS[host.state]}
        </span>
        <span className="host-sizes">{sizesLine(host)}</span>
      </span>
      <ChevronRight size={15} className="people-row__chev" aria-hidden />
    </button>
  );
}

// MARK: New host

function NewHostDialog({ workers, onClose }: { workers: readonly WorkerHosts[]; onClose: () => void }) {
  const [worker, setWorker] = useState(workers[0]?.worker ?? "");
  const entry = workers.find((w) => (w.worker ?? "") === worker) ?? workers[0];
  const kinds = entry?.options?.kinds ?? [];
  const available = kinds.filter((k) => k.available);
  const [kind, setKind] = useState<HostKind["kind"]>(available[0]?.kind ?? "vm");
  const chosen = available.find((k) => k.kind === kind) ?? available[0];
  const [sizes, setSizes] = useState<Sizes>(() => startSizes(chosen?.defaults));
  // Another worker or kind starts at its own defaults.
  useEffect(() => {
    if (!available.some((k) => k.kind === kind) && available[0]) setKind(available[0].kind);
  }, [worker]);
  useEffect(() => setSizes(startSizes(chosen?.defaults)), [worker, chosen?.kind]);
  const [name, setName] = useState("");
  const [tags, setTags] = useState("");
  const [refused, setRefused] = useState<string>();
  const [id, setId] = useState<string>();
  const job = useHostJob(id);
  const busy = useApp((s) => s.sharingBusy.has("host:create"));
  const at = store.hostAt(entry?.worker);
  const typed = name.trim();
  const nameError = typed && !validHostName(typed) ? "Use a-z, 0-9 and -." : undefined;
  const ready = !!typed && !nameError && !!chosen;
  useEffect(() => setRefused(undefined), [worker, kind, name, tags, sizes]);
  const create = async () => {
    if (!chosen) return;
    setRefused(undefined);
    const size = changedSize(sizes, chosen.defaults);
    const outcome = await store.hostRequest("create", { name: typed, kind: chosen.kind, ...(Object.keys(size).length ? { size } : {}), ...(parseTags(tags).length ? { tags: parseTags(tags) } : {}), ...(at ? { at } : {}) }, "host:create");
    if (outcome.kind !== "done") return setRefused(refusalText(outcome));
    setId(jobId(outcome) ?? store.jobOf(outcome.value)?.id ?? (outcome.value as { job?: { id?: string } })?.job?.id);
  };
  return (
    <Dialog
      title="New host"
      onClose={onClose}
      footer={
        job ? (
          <Button variant={job.state === "done" ? "primary" : "secondary"} onClick={onClose}>
            {job.state === "running" ? "Close, it keeps going" : "Done"}
          </Button>
        ) : (
          <>
            <Button onClick={onClose}>Cancel</Button>
            <Button variant="primary" busy={busy} disabled={!ready} onClick={() => void create()} id="host-create">
              Create
            </Button>
          </>
        )
      }
    >
      {job ? (
        <>
          <p className="small muted">{jobTitle(job)}</p>
          <JobProgress job={job} onRetry={() => void create()} retrying={busy} />
          {job.state === "done" && <p>{job.target} is linked. Its agents show with the fleet’s.</p>}
        </>
      ) : (
        <>
          {workers.length > 1 && (
            <label className="field">
              <span className="field__label">Made by</span>
              <select className="setting__select" id="host-worker" value={worker} onChange={(e) => setWorker(e.target.value)} aria-label="Made by">
                {workers.map((w) => (
                  <option key={w.worker ?? ""} value={w.worker ?? ""}>
                    {workerTitle(w)}
                  </option>
                ))}
              </select>
            </label>
          )}
          <label className="field">
            <span className="field__label">Name</span>
            <input id="host-name" value={name} onChange={(e) => setName(e.target.value.toLowerCase())} aria-label="Name" placeholder="lab" spellCheck={false} autoComplete="off" autoCapitalize="none" autoCorrect="off" className="mono" autoFocus />
            <span className={cx("field__help", nameError && "is-error")} aria-live="polite">
              {nameError ?? ""}
            </span>
          </label>
          <label className="field">
            <span className="field__label">Kind</span>
            {available.length > 0 && (
              <select className="setting__select" id="host-kind" value={chosen?.kind ?? kind} onChange={(e) => setKind(e.target.value as HostKind["kind"])} aria-label="Kind">
                {available.map((k) => (
                  <option key={k.kind} value={k.kind}>
                    {KIND_WORDS[k.kind]}
                  </option>
                ))}
              </select>
            )}
            <span className="field__help vm-footer">
              {chosen && <span>{chosen.kind === "vm" ? "VM: runs agents and container sandboxes." : "Micro VM: starts in seconds, runs agents only."}</span>}
              {kinds
                .filter((k) => !k.available)
                .map((k) => (
                  <span key={k.kind}>
                    {KIND_WORDS[k.kind]} can’t run on {entry?.worker ?? "this worker"}
                    {k.reason ? `: ${k.reason.replace(/\.$/, "")}` : ""}.
                  </span>
                ))}
            </span>
          </label>
          {chosen && <SizeSteppers sizes={sizes} onChange={setSizes} prefix="host" />}
          {entry?.options && <span className="field__help">{budgetLine(entry.options.budget)}</span>}
          <label className="field">
            <span className="field__label">Tags</span>
            <input id="host-tags" value={tags} onChange={(e) => setTags(e.target.value)} aria-label="Tags" placeholder="gpu, big" spellCheck={false} autoComplete="off" autoCapitalize="none" autoCorrect="off" />
            <span className="field__help">Its worker’s tags, as [worker] tags.</span>
          </label>
          {refused && (
            <p className="field__help is-error" role="alert" id="host-refused">
              {refused}
            </p>
          )}
        </>
      )}
    </Dialog>
  );
}

const refusalText = (outcome: RequestOutcome) => (outcome.kind === "failed" ? outcome.message : outcome.kind === "uncertain" ? `${outcome.message} It may or may not have happened; look before trying again.` : "");

// MARK: A host's page

function HostPage({ worker, name }: { worker: string; name: string }) {
  // Each selected value is the store's own, so the screen reads it again only when it changes.
  const index = useApp((s) => s.hostWorkers.findIndex((w, i) => (worker ? w.worker === worker : i === 0)));
  const entry = useApp((s) => s.hostWorkers[index]);
  const host = entry?.hosts.find((h) => h.name === name);
  const found = entry && host ? { at: index > 0 ? entry.worker : undefined, entry, host } : undefined;
  const loading = useApp((s) => s.hostsLoading);
  const at = found?.at;
  const running = useRunningJob(name, at);
  const [id, setId] = useState<string>();
  const followed = useHostJob(id);
  const job = followed?.state === "running" || followed?.state === "failed" ? followed : running;
  const [confirm, setConfirm] = useState<Confirmation>();
  const [agents, setAgents] = useState<string[]>();
  const [refused, setRefused] = useState<string>();
  const busy = useApp((s) => [...s.sharingBusy].some((k) => k.startsWith(`host:${worker}/${name}:`)));
  // A host on another worker being changed: its job there, whoever started it.
  const changing = !!host && ["creating", "updating", "busy"].includes(host.state);
  useEffect(() => {
    if (at && changing && !running) void store.findHostJob(at, name);
  }, [at, name, changing, !!running]);
  // A destroy that ended: the page closes.
  useEffect(() => {
    if (followed?.kind === "host_destroy" && followed.state === "done") openHost("");
  }, [followed?.state]);
  const madeBy = entry ? workerTitle(entry) : "";
  if (!found || !host) return loading ? <SkeletonRows count={4} label="Loading host" /> : <Empty title={`No host ${name}`}>It is no longer made here.</Empty>;
  const act = async (action: "start" | "stop" | "update" | "destroy") => {
    setRefused(undefined);
    const outcome = await store.hostRequest(action, { name, ...(at ? { at } : {}) }, `host:${worker}/${name}:${action}`);
    if (outcome.kind === "done") return setId(jobId(outcome) ?? (outcome.value as { job?: { id?: string } })?.job?.id);
    const named = outcome.kind === "failed" && outcome.reason === "host_busy" ? busyAgents(outcome.message, name) : undefined;
    if (named) return setAgents(named);
    setRefused(refusalText(outcome));
  };
  const working = !!job && job.state === "running";
  return (
    <section className="host-page" aria-label={host.name}>
      <SectionLabel title={host.name} as="h2" />
      <dl className="q-ruled">
        <Row id="host-state" label="State">
          {STATE_WORDS[host.state]}
        </Row>
        <Row id="host-kind" label="Kind">
          {KIND_WORDS[host.kind]}
        </Row>
        <Row id="host-made-by" label="Made by">
          {madeBy}
        </Row>
        <Row id="host-worker" label="Worker">
          {host.linked ? "Linked" : "Not linked"}
        </Row>
        <Row id="host-cpus" label="CPUs" mono>
          {host.cpus}
        </Row>
        <Row id="host-memory" label="Memory" mono>
          {gb(host.memory)}
        </Row>
        <Row id="host-disk" label="Disk" mono>
          {gb(host.disk)}
        </Row>
        <Row id="host-disk-used" label="Disk used" mono>
          {gb(host.diskUsed)} of {gb(host.disk)}
        </Row>
      </dl>
      {job && (
        <div className="host-job">
          <p className="small muted">{jobTitle(job)}</p>
          <JobProgress job={job} onRetry={job.kind === "host_create" ? undefined : () => void act(job.kind.replace("host_", "") as "start" | "stop" | "update" | "destroy")} retrying={busy} />
        </div>
      )}
      {!working && (
        <div className="host-actions">
          {host.state === "stopped" && (
            <Button id="host-start" busy={busy} onClick={() => void act("start")}>
              Start
            </Button>
          )}
          {host.state === "running" && (
            <Button id="host-stop" busy={busy} onClick={() => void act("stop")}>
              Stop
            </Button>
          )}
          <Button
            id="host-update"
            onClick={() =>
              setConfirm({
                title: `Update ${name}?`,
                message: "A new OS disk on this install’s host image. Its home disk stays. A running host stops and starts again.",
                confirm: "Update",
                onConfirm: () => void act("update"),
              })
            }
          >
            Update
          </Button>
          <Button
            id="host-destroy"
            variant="danger"
            onClick={() =>
              setConfirm({
                title: `Destroy ${name}?`,
                message: "Its worker leaves the fleet, and its VM and every disk of it are deleted.",
                confirm: `Destroy ${name}`,
                danger: true,
                onConfirm: () => void act("destroy"),
              })
            }
          >
            Destroy
          </Button>
        </div>
      )}
      {refused && (
        <p className="field__help is-error" role="alert">
          {refused}
        </p>
      )}
      {loading && <Spinner size={12} label="Refreshing" />}
      {confirm && <ConfirmDialog confirmation={confirm} onClose={() => setConfirm(undefined)} />}
      {agents && (
        <Dialog title={`Agents run on ${name}`} onClose={() => setAgents(undefined)} className="dialog--confirm" footer={<Button variant="primary" onClick={() => setAgents(undefined)}>OK</Button>}>
          <div id="host-busy">
            <ul className="host-busy__agents">
              {agents.map((a) => (
                <li key={a}>{a}</li>
              ))}
            </ul>
            <p className="muted">Stop them first.</p>
          </div>
        </Dialog>
      )}
    </section>
  );
}

function Row({ id, label, mono, children }: { id: string; label: string; mono?: boolean; children: React.ReactNode }) {
  return (
    <div className="q-ruled__row" id={id}>
      <dt className="q-ruled__label">{label}</dt>
      <dd className={cx("q-ruled__value", mono && "is-mono")}>{children}</dd>
    </div>
  );
}
