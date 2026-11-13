// People, container projects, and shares: the admin's People screen, the
// machine panel, new container projects with their jobs, the share sheet, the
// Claude login, and the marks shared chats carry (docs/app-protocol.md).
import { ArrowLeftRight, ArrowUpCircle, Box, Check, CircleAlert, Container, Copy, Download, FolderGit2, GitBranch, KeyRound, LogOut, Play, QrCode as QrIcon, RefreshCw, RotateCw, Share2, Square, Trash2, UserRound, UserRoundPlus, UsersRound, X } from "lucide-react";
import qrcode from "qrcode-generator";
import { useEffect, useMemo, useState } from "react";
import type { AgentMachine } from "../kit/models";
import { shortPath } from "../kit/launch";
import {
  type ContainerProject,
  type Job,
  type Pairing,
  type Person,
  type RemovalPlan,
  type SharedFrom,
  type ShareTo,
  type Share,
  type ReceivedShare,
  ONLY_CONTAINERS,
  cloneName,
  inputBlocked,
  jobSteps,
  shareable,
  sharedWith,
  until,
  validDisplayName,
  validPersonName,
  folderName,
  machineName,
  targetName,
  tokens,
  type LoginTarget,
  plainJobFailure,
  machineError,
  jobTitle,
  peopleJobs,
  switchTitle,
  type Instance,
  OWN_MACHINES,
} from "../kit/sharing";
import { relative } from "../kit/time";
import { type Provider, type ProviderEntry, type ProviderItem, isSwitch, needsReload, ownLine, projectSources, reloadSummary, statusLine, statusTone } from "../kit/providers";
import { type RequestOutcome, store, useApp } from "../model/store";
import { Button, type Confirmation, ConfirmDialog, Dialog, Empty, MachineMark, Segmented, SkeletonRows, Spinner, Switch, cx } from "./common";
import { finePointer } from "./viewport";
import { ProviderEntries, ProviderGlyph, ProviderItemsLink, SourcePicker } from "./Connections";

// MARK: Marks

/** A chat or project another person shares: "⇄ Georgi", dimmed while their Muxscope is out of reach. */
export function SharedMark({ shared, className }: { shared?: SharedFrom; className?: string }) {
  if (!shared) return null;
  const down = shared.state !== "linked";
  const title = `Shared by ${shared.by}${down ? ` · ${shared.by}’s Muxscope is not reachable` : ""}`;
  return (
    <span className={cx("shared-mark", down && "is-down", className)} title={title} aria-label={title} role="img">
      <ArrowLeftRight size={11} aria-hidden />
      <span className="shared-mark__by">{shared.by}</span>
    </span>
  );
}

/** A chat this person shares: a share glyph with how many see it. */
export function SharesMark({ shares, className }: { shares?: ShareTo[]; className?: string }) {
  const line = sharedWith(shares);
  if (!line) return null;
  const count = new Set(shares!.map((s) => s.name)).size;
  return (
    <span className={cx("shared-mark", className)} title={line} aria-label={line} role="img">
      <Share2 size={11} aria-hidden />
      <span className="shared-mark__by">{count}</span>
    </span>
  );
}

/** In place of the composer, why a shared chat takes no input. */
export function SharedInputLine({ shared }: { shared: SharedFrom }) {
  const why = inputBlocked(shared);
  if (!why) return null;
  return (
    <div className={cx("shared-line", shared.state !== "linked" && "is-down")} role="status">
      <ArrowLeftRight size={14} aria-hidden />
      <span>{why}</span>
    </div>
  );
}

// MARK: Jobs

/** No people yet: one array, so a selector that finds none returns the same one. */
const NOBODY: readonly Person[] = [];

const STEP_GLYPH = {
  done: <Check size={13} aria-hidden />,
  running: <Spinner size={13} label="Working" />,
  failed: <X size={13} aria-hidden />,
  waiting: <span className="job__dot" aria-hidden />,
};

/** A job's steps as they go, the failing one's output, and Retry. */
export function JobProgress({ job, onRetry, retrying }: { job: Job; onRetry?: () => void; retrying?: boolean }) {
  const simple = useApp((s) => s.simple);
  return (
    <div className={cx("job", `is-${job.state}`)} aria-label={`${job.step_label ?? "Starting"}: ${job.state}`}>
      <ol className="job__steps">
        {job.state === "running" && !job.step && (
          <li className="job__step is-running">
            <span className="job__glyph">{STEP_GLYPH.running}</span>
            <span>Starting…</span>
          </li>
        )}
        {jobSteps(job).map(({ step, label, state }) => (
          <li key={step} className={cx("job__step", `is-${state}`)}>
            <span className="job__glyph">{STEP_GLYPH[state]}</span>
            <span>{label}</span>
          </li>
        ))}
      </ol>
      {job.state === "failed" && (
        <>
          {/* Simple says what it means; the log stays a tap away. */}
          {simple ? (
            <>
              <p className="job__plain tone-alarm-text">{plainJobFailure(job.kind, job.error)}</p>
              {job.error && (
                <details className="job__details small">
                  <summary>Details</summary>
                  <pre className="job__error">{job.error}</pre>
                </details>
              )}
            </>
          ) : (
            job.error && <pre className="job__error">{job.error}</pre>
          )}
          {onRetry && (
            <Button size="sm" icon={<RotateCw size={14} />} busy={retrying} onClick={onRetry}>
              Retry
            </Button>
          )}
        </>
      )}
    </div>
  );
}

/** The job a request started, live from `jobs` events; `undefined` before any. */
function useJob(id?: string): Job | undefined {
  return useApp((s) => (id ? s.state.jobs?.find((j) => j.id === id) : undefined));
}

const jobId = (outcome: RequestOutcome): string | undefined => (outcome.kind === "done" ? store.jobOf(outcome.value)?.id ?? jobRef(outcome.value) : undefined);
function jobRef(value: unknown): string | undefined {
  const job = (value as { job?: unknown } | null)?.job;
  if (typeof job === "string") return job;
  const id = (job as { id?: unknown } | null)?.id;
  return typeof id === "string" ? id : undefined;
}

// MARK: Pairing

/** A QR code of `text`, drawn as one SVG path in the ink colour. */
export function QrCode({ text, size = 176 }: { text: string; size?: number }) {
  const path = useMemo(() => {
    const qr = qrcode(0, "M");
    qr.addData(text);
    qr.make();
    const count = qr.getModuleCount();
    let d = "";
    for (let y = 0; y < count; y++) for (let x = 0; x < count; x++) if (qr.isDark(y, x)) d += `M${x + 2} ${y + 2}h1v1h-1z`;
    return { d, count: count + 4 };
  }, [text]);
  return (
    <svg className="qr" width={size} height={size} viewBox={`0 0 ${path.count} ${path.count}`} role="img" aria-label="Pairing QR code" shapeRendering="crispEdges">
      <rect width={path.count} height={path.count} className="qr__paper" />
      <path d={path.d} className="qr__ink" />
    </svg>
  );
}

/** What the admin hands a new person: the code, its QR, the address, and the tailnet reminder. */
export function PairingHandover({ pairing, person }: { pairing: Pairing; person: string }) {
  const copy = (text: string, what: string) => void navigator.clipboard?.writeText(text).then(() => store.showToast(`${what} copied`));
  return (
    <div className="handover">
      <QrCode text={pairing.qr || pairing.code} />
      <div className="handover__text">
        <span className="field__label">Pairing code for {person}</span>
        <div className="handover__code">
          <code className="mono">{pairing.code}</code>
          <Button size="sm" variant="ghost" label="Copy code" icon={<Copy size={14} />} onClick={() => copy(pairing.code, "Code")} />
        </div>
        {pairing.web_url && (
          <>
            <span className="field__label">Web address</span>
            <div className="handover__code">
              <code className="mono">{pairing.web_url}</code>
              <Button size="sm" variant="ghost" label="Copy address" icon={<Copy size={14} />} onClick={() => copy(pairing.web_url, "Address")} />
            </div>
          </>
        )}
        {pairing.expires_ms > 0 && <span className="small muted">Expires {until(pairing.expires_ms)}.</span>}
        <p className="small muted">Their phone or computer needs access to this tailnet to reach that address.</p>
      </div>
    </div>
  );
}

// MARK: People

/** The admin's People screen: each person's Muxscope, their projects' machines, and what the admin does for them. */
export function People() {
  const admin = useApp((s) => s.state.admin);
  const simple = useApp((s) => s.simple);
  const instances = useApp((s) => s.instances);
  const machinesShared = useApp((s) => s.machinesShared);
  const error = useApp((s) => s.instancesError);
  const online = useApp((s) => s.link.kind === "online");
  const busy = useApp((s) => s.sharingBusy);
  const [adding, setAdding] = useState(false);
  const [pairing, setPairing] = useState<{ person: string; pairing: Pairing }>();
  const [removing, setRemoving] = useState<{ name: string; display: string; plan: RemovalPlan }>();
  const [renaming, setRenaming] = useState<{ name: string; display: string }>();
  const [machine, setMachine] = useState<{ instance: string; display: string; project: string }>();
  const allJobs = useApp((s) => s.state.jobs);
  const jobs = useMemo(() => peopleJobs(allJobs), [allJobs]);
  useEffect(() => {
    if (online && admin) void store.refreshInstances();
  }, [online, admin]);
  // Any person's job that ends, here or on another device, changes the list: read it again.
  const ended = useApp((s) => (s.state.jobs ?? []).filter((j) => j.kind.startsWith("instance_") && j.state !== "running").map((j) => j.id).join(" "));
  useEffect(() => {
    if (ended && online && admin) void store.refreshInstances();
  }, [ended]);
  if (!admin) {
    return (
      <main className="screen" aria-label="People">
        <header className="screen__head">
          <h1>People</h1>
        </header>
        <div className="screen__body">
          <Empty icon={<UsersRound size={22} />} title="Only the admin manages people" />
        </div>
      </main>
    );
  }
  const behind = (instances ?? []).filter((i) => !i.current).length;
  const update = async (name?: string) => {
    await store.sharing("people", "update", name ? { name } : {}, name ? `update:${name}` : "update", undefined, 60);
  };
  const displayOf = (name: string) => instances?.find((i) => i.name === name)?.display_name ?? name;
  /** A job's row title: a switch started here says what it switches; the worker calls it an update. */
  const titleOf = (job: Job) => {
    const share = startedSwitches.get(job.id);
    return share ? switchTitle(share.name, share.on, displayOf(share.instance)) : jobTitle(job);
  };
  const retry = (job: Job) => {
    const share = startedSwitches.get(job.id);
    if (share) return void store.sharing("people", "share", { name: share.instance, provider: share.provider, on: share.on }, `share:${share.instance}:${share.provider}`, undefined, 60, true).then((outcome) => {
      const again = jobId(outcome);
      if (again) startedSwitches.set(again, share);
    });
    if (job.kind === "instance_add") return void store.sharing("people", "add", { name: job.target }, "add", undefined, 60);
    if (job.kind === "instance_update") return void update(!job.target || job.target === "all" ? undefined : job.target);
  };
  const pair = async (name: string, display: string) => {
    const result = await store.pairPerson(name);
    if (result) setPairing({ person: display, pairing: result });
  };
  return (
    <main className="screen screen--people" aria-label="People">
      <header className="screen__head">
        <h1>People</h1>
        <span className="screen__spacer" />
        {behind > 0 && !simple && (
          <Button size="sm" icon={<Download size={14} />} busy={busy.has("update")} onClick={() => void update()}>
            Update all
          </Button>
        )}
        <Button size="sm" variant="primary" icon={<UserRoundPlus size={14} />} onClick={() => setAdding(true)}>
          Add person
        </Button>
      </header>
      <div className="screen__body">
        <div className="people">
          {jobs.length > 0 && (
            <section className="panel" aria-label="In progress">
              <h2>In progress</h2>
              {jobs.map((job) => (
                <div key={job.id} className="people__job">
                  <strong>{titleOf(job)}</strong>
                  <JobProgress job={job} onRetry={job.kind === "instance_remove" && !startedSwitches.has(job.id) ? undefined : () => retry(job)} />
                </div>
              ))}
            </section>
          )}
          {machinesShared?.items && (
            <section className="panel person" aria-label="Your container projects">
              <div className="person__head">
                <Container size={18} aria-hidden />
                <div className="setting__text">
                  <strong>Your container projects</strong>
                </div>
              </div>
              <ProviderItemsLink provider={machinesShared} owner={OWN_MACHINES} />
            </section>
          )}
          {!instances && !error && <SkeletonRows count={3} label="Loading people" />}
          {error && !instances && <Empty icon={<CircleAlert size={22} />} title="Couldn’t list people">{error}</Empty>}
          {instances && !instances.length && (
            <Empty icon={<UsersRound size={22} />} title="Nobody else yet" action={<Button icon={<UserRoundPlus size={14} />} onClick={() => setAdding(true)}>Add person</Button>}>
              Each person gets their own Muxscope on this computer, with their own chats. Their agents run only in their container projects.
            </Empty>
          )}
          {instances?.map((i) => (
            <section key={i.name} className="panel person" aria-label={i.display_name}>
              <div className="person__head">
                <UserRound size={18} aria-hidden />
                <div className="setting__text">
                  <strong>{i.display_name}</strong>
                  {simple ? <span className="small muted">{i.projects.length === 1 ? "1 project" : `${i.projects.length} projects`}</span> : <span className="small muted mono">{i.name}</span>}
                </div>
                <span className={cx("person__state small", i.worker_running && i.link === "linked" ? "tone-live-text" : "tone-alarm-text")}>{i.worker_running && i.link === "linked" ? "Up" : i.worker_running ? "Not linked" : "Down"}</span>
                {!simple && <span className={cx("small", i.current ? "muted" : "tone-ask-text")}>{i.current ? "Current" : "Behind"}</span>}
              </div>
              {i.state && i.state !== "ready" && <p className="small tone-alarm-text">{i.state}</p>}
              {/* Simple shows a person's address only while it needs the admin. */}
              {i.address && (!simple || i.address.state === "waiting" || i.address.state === "unavailable") && (
                <p className={cx("small person__address", i.address.state === "waiting" ? "tone-ask-text" : i.address.state === "unavailable" ? "tone-alarm-text" : "muted")}>
                  {i.address.state === "waiting" && <strong>Waiting for approval. </strong>}
                  {i.address.note}
                </p>
              )}
              {i.address?.policy && !simple && (
                <details className="person__policy small">
                  <summary>Policy snippet for every name</summary>
                  <pre className="mono">{i.address.policy}</pre>
                  <Button size="sm" variant="ghost" label="Copy policy snippet" icon={<Copy size={14} />} onClick={() => void navigator.clipboard?.writeText(i.address!.policy!).then(() => store.showToast("Policy snippet copied"))} />
                </details>
              )}
              <PersonCapabilities instance={i} />
              {i.providers
                .filter((p) => p.items && p.origin !== "own")
                .map((p) => (
                  <ProviderItemsLink key={p.id} provider={p} owner={i.name} />
                ))}
              {!simple && <ul className="person__projects" aria-label={`${i.display_name}’s projects`}>
                {i.projects.length === 0 && <li className="small muted">No projects yet</li>}
                {i.projects.map((p) =>
                  p.machine ? (
                    <li key={p.name}>
                      <button type="button" className="person__project" onClick={() => setMachine({ instance: i.name, display: i.display_name, project: p.name })} aria-label={`${p.name} machine`}>
                        <span className="mono">{p.name}</span>
                        <MachineMark machine={p.machine} named={false} />
                      </button>
                    </li>
                  ) : (
                    <li key={p.name} className="person__project is-plain">
                      <span className="mono">{p.name}</span>
                    </li>
                  ),
                )}
              </ul>}
              <div className="person__actions">
                <Button size="sm" icon={<QrIcon size={14} />} busy={busy.has(`pair:${i.name}`)} onClick={() => void pair(i.name, i.display_name)}>
                  New pairing code
                </Button>
                {!i.current && !simple && (
                  <Button size="sm" icon={<Download size={14} />} busy={busy.has(`update:${i.name}`)} onClick={() => void update(i.name)}>
                    Update
                  </Button>
                )}
                <Button size="sm" variant="ghost" onClick={() => setRenaming({ name: i.name, display: i.display_name })}>
                  Rename
                </Button>
                <span className="screen__spacer" />
                <Button
                  size="sm"
                  variant="danger"
                  icon={<Trash2 size={14} />}
                  busy={busy.has(`remove:${i.name}`)}
                  onClick={async () => {
                    const plan = await store.removalPlan("people", { name: i.name }, `remove:${i.name}`);
                    if (plan) setRemoving({ name: i.name, display: i.display_name, plan });
                  }}
                >
                  Remove
                </Button>
              </div>
            </section>
          ))}
          <p className="small muted">A paired admin device can add and remove people and their containers on this computer. Revoke a lost one at once.</p>
        </div>
      </div>
      {adding && <AddPersonDialog onClose={() => setAdding(false)} />}
      {pairing && (
        <Dialog title={`Pair ${pairing.person}`} onClose={() => setPairing(undefined)} footer={<Button onClick={() => setPairing(undefined)}>Done</Button>}>
          <PairingHandover pairing={pairing.pairing} person={pairing.person} />
        </Dialog>
      )}
      {removing && <RemovePersonDialog {...removing} onClose={() => setRemoving(undefined)} />}
      {renaming && <RenamePersonDialog {...renaming} onClose={() => setRenaming(undefined)} />}
      {machine && <MachinePanel project={machine.project} instance={machine.instance} owner={machine.display} onClose={() => setMachine(undefined)} />}
    </main>
  );
}

/** The provider switches this device started, by job: the worker calls each an update, so In progress says what it switches. */
const startedSwitches = new Map<string, { instance: string; provider: string; name: string; on: boolean }>();

/**
 * What a person takes from the admin: one switch per provider the admin gives
 * (its actions `share`/`unshare`), and a line for each of their own. A switch
 * sends `share` and follows its job; once the job ends it shows the registry
 * again, as `instances` says, never what was asked.
 */
function PersonCapabilities({ instance }: { instance: Instance }) {
  const simple = useApp((s) => s.simple);
  const [asked, setAsked] = useState<{ id: string; on: boolean; job?: string }>();
  const [refusal, setRefusal] = useState<string>();
  const job = useJob(asked?.job);
  const sending = useApp((s) => !!asked && s.sharingBusy.has(`share:${instance.name}:${asked.id}`));
  const working = sending || job?.state === "running" || (!!asked?.job && !job);
  // Once the job ended, the registry as People reads it again; until that arrives, no new switch.
  const [rereading, setRereading] = useState<string>();
  useEffect(() => {
    if (!job || job.state === "running") return;
    setRereading(asked?.id);
    setAsked(undefined);
  }, [job?.state]);
  useEffect(() => setRereading(undefined), [instance]);
  useEffect(() => {
    if (!rereading) return;
    // A reread that never arrives frees the switches all the same.
    const t = setTimeout(() => setRereading(undefined), 10_000);
    return () => clearTimeout(t);
  }, [rereading]);
  const switches = instance.providers.filter((p) => isSwitch(p) && !p.items);
  const lines = instance.providers.filter((p) => !isSwitch(p) && p.origin === "own" && !p.items);
  if (!switches.length && !lines.length) return null;
  const share = async (id: string, on: boolean) => {
    setRefusal(undefined);
    setAsked({ id, on });
    const outcome = await store.sharing("people", "share", { name: instance.name, provider: id, on }, `share:${instance.name}:${id}`, undefined, 60, true);
    const jobOf = jobId(outcome);
    if (jobOf) {
      const provider = instance.providers.find((p) => p.id === id);
      startedSwitches.set(jobOf, { instance: instance.name, provider: id, name: provider?.name ?? id, on });
      setAsked({ id, on, job: jobOf });
      return;
    }
    setAsked(undefined);
    if (outcome.kind === "failed") setRefusal(outcome.message);
    void store.refreshInstances();
  };
  return (
    <div className="person__takes" role="group" aria-label={`What ${instance.display_name} takes from you`}>
      {switches.length > 0 && (
        <>
          <span className="small muted">Takes from you</span>
          <ul>
            {switches.map((p) => {
              const pending = asked?.id === p.id && working ? asked : undefined;
              const note = p.state.detail;
              return (
                <li key={p.id} className="setting">
                  <div className="setting__text">
                    <strong>{p.name}</strong>
                    {!simple && p.description && <span className="small muted">{p.description}</span>}
                    {note && <span className="small muted">{note}</span>}
                  </div>
                  {(pending || rereading === p.id) && <Spinner size={13} label="Working" />}
                  <Switch checked={pending ? pending.on : p.state.status === "shared"} label={p.name} disabled={working || !!rereading} onChange={(on) => void share(p.id, on)} />
                </li>
              );
            })}
          </ul>
        </>
      )}
      {lines.length > 0 && (
        <ul className="person__own" aria-label={`${instance.display_name}’s own connections`}>
          {lines.map((p) => (
            <li key={p.id} className="small muted">
              {ownLine(p)}
            </li>
          ))}
        </ul>
      )}
      {refusal && (
        <p className="small tone-alarm-text" role="alert">
          {refusal}
        </p>
      )}
    </div>
  );
}

/**
 * A provider with rows the admin picks one by one for a person (or their own
 * container projects): its status line, Reload when it offers one, and each
 * row's switch and "Share with everyone". Turning on a row whose kind needs a
 * reload asks whether to reload now. What shows is `instances` read again,
 * never what was asked.
 */
/**
 * A provider's rows on their own screen: for a person or the admin's container
 * projects, "For {whom}" with each row's switch and "Share with everyone"; on
 * this person's own Connections, read-only.
 */
export function ProviderItems({ provider: id, owner }: { provider: string; owner: string }) {
  const online = useApp((s) => s.link.kind === "online");
  const admin = useApp((s) => s.state.admin);
  const machines = owner === OWN_MACHINES;
  const instance = useApp((s) => (owner && !machines ? s.instances?.find((i) => i.name === owner) : undefined));
  const found = useApp((s) => (!owner ? s.state.providers?.find((p) => p.id === id) : machines ? (s.machinesShared?.id === id ? s.machinesShared : undefined) : instance?.providers.find((p) => p.id === id)));
  const read = useApp((s) => (!owner ? !!s.state.providers : !!s.instances));
  const error = useApp((s) => (!owner ? s.providersError : s.instancesError));
  useEffect(() => {
    if (!online) return;
    if (!owner) void store.refreshProviders();
    else if (admin) void store.refreshInstances();
  }, [online, owner, admin]);
  const whom = machines ? "your container projects" : instance?.display_name ?? owner;
  return (
    <main className="screen screen--items" aria-label={found?.name ?? "Shared"}>
      <header className="screen__head">
        <h1>{found?.name ?? "Shared"}</h1>
      </header>
      <div className="screen__body">
        <div className="settings">
          {found ? (
            owner ? (
              <section className="panel" aria-label={`For ${whom}`}>
                <h2>For {whom}</h2>
                {found.description && <p className="small muted">{found.description}</p>}
                <SharedPicker provider={found} name={owner} their={machines ? "Your container projects’" : "Their"} everyone={!machines} />
              </section>
            ) : (
              <section className="panel" aria-label={found.name}>
                <div role="group" aria-label={found.name}>
                  {found.description && <p className="small muted">{found.description}</p>}
                  <p className={cx("small", statusTone(found) === "alarm" ? "tone-alarm-text" : "muted")}>{statusLine(found)}</p>
                  <ProviderEntries entries={found.items ?? []} label={found.name} />
                </div>
              </section>
            )
          ) : error ? (
            <p className="small tone-alarm-text" role="alert">
              {error}
            </p>
          ) : read ? (
            <p className="small muted">This is no longer here.</p>
          ) : (
            <SkeletonRows count={3} label="Loading" />
          )}
        </div>
      </div>
    </main>
  );
}

function SharedPicker({ provider, name, their, everyone }: { provider: Provider; name: string; their: string; everyone: boolean }) {
  const [pending, setPending] = useState<{ id: string; on: boolean; everyone: boolean }>();
  const [asking, setAsking] = useState<{ entry: ProviderEntry; on: boolean; everyone: boolean }>();
  const [reloading, setReloading] = useState(false);
  const [refusal, setRefusal] = useState<string>();
  const reloadBusy = useApp((s) => s.sharingBusy.has(`reload:${name}`));
  const send = async (entry: ProviderEntry, on: boolean, all: boolean, reload: boolean) => {
    setRefusal(undefined);
    setPending({ id: entry.id, on, everyone: all });
    const args = { name, provider: provider.id, item: entry.id, on, ...(all ? { everyone: true } : {}), ...(reload ? { reload: true } : {}) };
    const outcome = await store.sharing("people", "share", args, `item:${name}:${entry.id}`, undefined, 60, true);
    if (outcome.kind === "failed") setRefusal(outcome.message);
    else if (outcome.kind === "done" && reload) store.showToast(reloadSummary(outcome.value));
    await store.refreshInstances();
    setPending(undefined);
  };
  const [confirm, setConfirm] = useState<Confirmation>();
  const change = (entry: ProviderEntry, on: boolean, all: boolean) => {
    // Everyone's switch asks first, as on iOS, and never about a reload.
    if (all)
      setConfirm({
        title: on ? `Share ${entry.title} with everyone?` : `Stop sharing ${entry.title} with everyone?`,
        message: on ? "Everyone has it, now and people you add later, until you stop it here." : "Each person keeps it only where you turned it on for them.",
        confirm: on ? "Share with everyone" : "Stop sharing with everyone",
        danger: !on,
        onConfirm: () => void send(entry, on, true, false),
      });
    else if (on && needsReload(entry)) setAsking({ entry, on, everyone: false });
    else void send(entry, on, all, false);
  };
  const reload = async () => {
    setRefusal(undefined);
    const outcome = await store.sharing("people", "reload", { name }, `reload:${name}`, undefined, 60, true);
    if (outcome.kind === "failed") setRefusal(outcome.message);
    else if (outcome.kind === "done") store.showToast(reloadSummary(outcome.value));
    void store.refreshInstances();
  };
  return (
    <div className="shared-picker" role="group" aria-label={provider.name}>
      <div className="setting">
        <ProviderGlyph provider={provider} size={16} />
        <div className="setting__text">
          <strong>{provider.name}</strong>
          <span className={cx("small", statusTone(provider) === "live" ? "tone-live-text" : statusTone(provider) === "alarm" ? "tone-alarm-text" : "muted")}>{statusLine(provider)}</span>
        </div>
        {provider.actions.includes("reload") && (
          <Button size="sm" icon={<RotateCw size={14} />} busy={reloadBusy} onClick={() => setReloading(true)}>
            Reload their sessions
          </Button>
        )}
      </div>
      <ProviderEntries
        entries={provider.items ?? []}
        label={provider.name}
        edits={{ pending, disabled: !!pending, everyone, onSwitch: (entry, on) => change(entry, on, false), onEveryone: (entry, on) => change(entry, on, true) }}
      />
      {refusal && (
        <p className="small tone-alarm-text" role="alert">
          {refusal}
        </p>
      )}
      {asking && (
        <Dialog
          title={`Share ${asking.entry.title}`}
          onClose={() => setAsking(undefined)}
          className="dialog--confirm"
          footer={
            <>
              <Button
                onClick={() => {
                  setAsking(undefined);
                  void send(asking.entry, asking.on, asking.everyone, false);
                }}
              >
                Later
              </Button>
              <Button
                variant="primary"
                onClick={() => {
                  setAsking(undefined);
                  void send(asking.entry, asking.on, asking.everyone, true);
                }}
              >
                Now
              </Button>
            </>
          }
        >
          <p>
            {their} running conversations get it after a reload. Reload them now?
          </p>
          <p className="small muted">Each reloads once idle; nothing working, asking, or waiting for approval is interrupted.</p>
        </Dialog>
      )}
      {confirm && <ConfirmDialog confirmation={confirm} onClose={() => setConfirm(undefined)} />}
      {reloading && (
        <Dialog
          title="Reload their sessions"
          onClose={() => setReloading(false)}
          className="dialog--confirm"
          footer={
            <>
              <Button onClick={() => setReloading(false)}>Later</Button>
              <Button
                variant="primary"
                onClick={() => {
                  setReloading(false);
                  void reload();
                }}
              >
                Now
              </Button>
            </>
          }
        >
          <p>{their} running conversations get what you share after a reload. Reload them now?</p>
          <p className="small muted">Each reloads once idle; nothing working, asking, or waiting for approval is interrupted.</p>
        </Dialog>
      )}
    </div>
  );
}

function AddPersonDialog({ onClose }: { onClose: () => void }) {
  const [name, setName] = useState("");
  const [display, setDisplay] = useState("");
  const [id, setId] = useState<string>();
  const [pairing, setPairing] = useState<Pairing>();
  const job = useJob(id);
  const busy = useApp((s) => s.sharingBusy.has("add") || s.sharingBusy.has(`pair:${name}`));
  const people = useApp((s) => s.state.people ?? NOBODY);
  const instances = useApp((s) => s.instances);
  const shownName = display.trim() || name;
  const nameOk = validPersonName(name);
  const displayOk = !display.trim() || validDisplayName(display.trim());
  // Someone already here, by their user's name or the one others see.
  const taken = (typed: string) =>
    !!typed &&
    [...people.flatMap((p) => [p.name, p.display_name]), ...(instances ?? []).flatMap((i) => [i.name, i.display_name])].some((known) => !!known && known.toLowerCase() === typed.toLowerCase());
  const nameTaken = taken(name);
  const displayTaken = !!display.trim() && taken(display.trim());
  useEffect(() => {
    if (!instances) void store.refreshInstances();
  }, []);
  const start = async () => {
    const outcome = await store.sharing("people", "add", { name, ...(display.trim() ? { display_name: display.trim() } : {}) }, "add", undefined, 60);
    setId(jobId(outcome));
  };
  // Done brings the code to hand over, once their Muxscope linked; if it was
  // still starting, a new code is a tap away rather than a refusal.
  useEffect(() => {
    if (job?.state !== "done" || pairing) return;
    void store.refreshInstances();
    if (job.pairing) setPairing(job.pairing);
  }, [job?.state, job?.pairing]);
  const newCode = async () => {
    const p = await store.pairPerson(name);
    if (p) setPairing(p);
  };
  return (
    <Dialog
      title={pairing ? `Pair ${shownName}` : "Add person"}
      onClose={onClose}
      footer={
        job ? (
          <Button variant={job.state === "done" ? "primary" : "secondary"} onClick={onClose}>
            {job.state === "running" ? "Close, it keeps going" : "Done"}
          </Button>
        ) : (
          <>
            <Button onClick={onClose}>Cancel</Button>
            <Button variant="primary" busy={busy} disabled={!nameOk || !displayOk || nameTaken || displayTaken} onClick={() => void start()}>
              Add
            </Button>
          </>
        )
      }
    >
      {!job && (
        <>
          <label className="field">
            <span className="field__label">Name</span>
            <input value={name} onChange={(e) => setName(e.target.value.trim().toLowerCase())} placeholder="ana" aria-label="Name" autoFocus={finePointer()} spellCheck={false} autoComplete="off" autoCapitalize="none" autoCorrect="off" />
            <span className={cx("field__help", ((name && !nameOk) || nameTaken) && "is-error")} aria-live="polite">
              {nameTaken ? "Someone is already called that." : name && !nameOk ? "Lowercase letters, digits, dashes, and underscores, starting with a letter." : "Lowercase letters, digits, dashes, and underscores."}
            </span>
          </label>
          <label className="field">
            <span className="field__label">Display name</span>
            <input value={display} onChange={(e) => setDisplay(e.target.value)} placeholder={name || "Ana"} aria-label="Display name" spellCheck={false} autoComplete="off" />
            <span className={cx("field__help", (!displayOk || displayTaken) && "is-error")} aria-live="polite">
              {displayTaken ? "Someone is already called that." : displayOk ? "What others see when they share with them." : "1–40 characters, no quotes."}
            </span>
          </label>
        </>
      )}
      {job && !pairing && <JobProgress job={job} onRetry={() => void start()} retrying={busy} />}
      {job?.state === "done" && !pairing && (
        <div className="pair-later">
          <p className="small muted">{shownName}’s Muxscope is still starting. Make a pairing code once it is up.</p>
          <Button variant="primary" busy={busy} onClick={() => void newCode()}>
            New pairing code
          </Button>
        </div>
      )}
      {pairing && <PairingHandover pairing={pairing} person={shownName} />}
    </Dialog>
  );
}

function RenamePersonDialog({ name, display, onClose }: { name: string; display: string; onClose: () => void }) {
  const [value, setValue] = useState(display);
  const busy = useApp((s) => s.sharingBusy.has(`rename:${name}`));
  const ok = validDisplayName(value.trim());
  const save = async () => {
    const outcome = await store.sharing("people", "rename", { name, display_name: value.trim() }, `rename:${name}`, `${name} is now ${value.trim()}`);
    if (outcome.kind === "done") {
      void store.refreshInstances();
      onClose();
    }
  };
  return (
    <Dialog
      title={`Rename ${display}`}
      onClose={onClose}
      className="dialog--confirm"
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button variant="primary" busy={busy} disabled={!ok || value.trim() === display} onClick={() => void save()}>
            Rename
          </Button>
        </>
      }
    >
      <label className="field">
        <span className="field__label">Display name</span>
        <input value={value} onChange={(e) => setValue(e.target.value)} onKeyDown={(e) => e.key === "Enter" && ok && void save()} autoFocus spellCheck={false} autoComplete="off" />
        {!ok && <span className="field__help is-error">1–40 characters, no quotes.</span>}
      </label>
    </Dialog>
  );
}

function RemovePersonDialog({ name, display, plan, onClose }: { name: string; display: string; plan: RemovalPlan; onClose: () => void }) {
  const [typed, setTyped] = useState("");
  const [id, setId] = useState<string>();
  const job = useJob(id);
  const busy = useApp((s) => s.sharingBusy.has(`remove:${name}`));
  const remove = async () => {
    const outcome = await store.sharing("people", "remove", { plan: plan.plan }, `remove:${name}`, undefined, 60);
    setId(jobId(outcome));
  };
  useEffect(() => {
    if (job?.state === "done") void store.refreshInstances();
  }, [job?.state]);
  return (
    <Dialog
      title={job?.state === "done" ? `${display} was removed` : job?.state === "failed" ? `Removing ${display} failed` : job ? `Removing ${display}` : `Remove ${display}?`}
      onClose={onClose}
      footer={
        job ? (
          <Button onClick={onClose}>{job.state === "running" ? "Close, it keeps going" : "Done"}</Button>
        ) : (
          <>
            <Button onClick={onClose}>Cancel</Button>
            <Button variant="danger" busy={busy} disabled={typed !== name} onClick={() => void remove()}>
              Remove {display}
            </Button>
          </>
        )
      }
    >
      {job ? (
        <JobProgress job={job} />
      ) : (
        <>
          {plan.lines.length > 0 && (
            <ul className="confirm__items">
              {plan.lines.map((line, i) => (
                <li key={i}>{line}</li>
              ))}
            </ul>
          )}
          <label className="field">
            <span className="field__label">Type {name} to remove them</span>
            <input value={typed} onChange={(e) => setTyped(e.target.value)} autoFocus spellCheck={false} autoComplete="off" aria-label={`Type ${name} to confirm`} />
          </label>
        </>
      )}
    </Dialog>
  );
}

// MARK: Machine panel

const CONTAINER_STATE: Record<ContainerProject["state"], string> = {
  running: "Running",
  stopped: "Stopped",
  unreachable: "Not reachable",
  unavailable: "Unavailable",
  absent: "Not finished",
};

/** A container project's machine: its state and what can be done to it. Another person's opens from People, never their chats. */
export function MachinePanel({ project, instance, owner, onClose }: { project: string; instance?: string; owner?: string; onClose: () => void }) {
  const list = useApp((s) => s.containers[instance ?? ""]);
  const error = useApp((s) => s.containersError);
  const busy = useApp((s) => s.sharingBusy);
  const p = list?.find((x) => x.name === project);
  const [id, setId] = useState<string>();
  const [recreating, setRecreating] = useState(false);
  /** What the last fetch said, shown here rather than in a toast behind the panel. */
  const [said, setSaid] = useState<string>();
  // Simple mode: its state, agents, Start or Stop, Remove, and Update once its image is old.
  const simple = useApp((s) => s.simple);
  /** The project being removed, as it was: once it goes from the list, its removal still shows. */
  const [removing, setRemoving] = useState<ContainerProject>();
  const job = useJob(id);
  useEffect(() => {
    void store.refreshContainers(instance);
  }, [instance]);
  /** What an action or job asked of the machine, shown plainly until the list agrees, as the worker's list lags. */
  const [expecting, setExpecting] = useState<{ state: "running" | "stopped"; label: string; until: number }>();
  const expect = (state: "running" | "stopped") => setExpecting({ state, label: state === "running" ? "Starting…" : "Stopping…", until: Date.now() + 45_000 });
  useEffect(() => {
    if (!job || job.state === "running") return;
    void store.refreshContainers(instance);
    // A recreated machine starts again; a job that failed leaves it as the list says.
    if (job.state === "done" && job.kind === "machine_recreate") expect("running");
  }, [job?.state]);
  useEffect(() => {
    if (!expecting) return;
    if (p?.state === expecting.state || Date.now() > expecting.until) return setExpecting(undefined);
    const timer = setTimeout(() => void store.refreshContainers(instance), 1500);
    return () => clearTimeout(timer);
  }, [expecting, p?.state, list]);
  const args = (extra: Record<string, unknown> = {}) => ({ name: project, ...(instance ? { instance } : {}), ...extra });
  const act = async (action: string, done?: string) => {
    // Recreate was confirmed, its stopping included.
    const extra = action === "recreate" ? { stop: true } : {};
    const outcome = await store.sharing("projects", action, args(extra), `machine:${action}:${project}`, done, action === "recreate" || action === "update" ? 60 : 45);
    const started = jobId(outcome);
    if (started) setId(started);
    if (outcome.kind === "done" && (action === "start" || action === "stop")) expect(action === "start" ? "running" : "stopped");
    // Fetch says what it brought over, in the worker's words, in the panel, as on iOS.
    if (outcome.kind === "done" && action === "fetch") {
      const text = (outcome.value as { said?: unknown } | undefined)?.said;
      setSaid(typeof text === "string" && text.trim() ? text.trim() : "Fetched");
    }
    void store.refreshContainers(instance);
  };
  // As asked while the list catches up: Stop right after Start, Start right after Stop.
  const running = expecting ? expecting.state === "running" : p?.state === "running";
  // A recorded project with no machine is being made while its create runs; else it was never finished.
  const creating = useApp((s) => !!s.state.jobs?.some((j) => j.kind === "project_create" && j.state === "running" && j.target === project && (j.instance ?? "") === (instance ?? "")));
  const absent = p?.state === "absent";
  return (
    <Dialog title={<span className="machine-title"><Container size={16} aria-hidden /> {owner ? `${owner}’s ${project}` : project}</span>} onClose={onClose} className="machine-panel">
      {!list && !error && <SkeletonRows count={2} label="Loading the machine" />}
      {error && !list && <p className="tone-alarm-text small">{error}</p>}
      {list && !p && !removing && <p className="muted">{project} isn’t a container project.</p>}
      {p && (
        <>
          <dl className="facts">
            <div>
              <dt>Machine</dt>
              <dd className={cx(expecting ? "muted" : running ? "tone-live-text" : p.state === "stopped" ? "muted" : "tone-alarm-text")} aria-live="polite">
                {expecting ? expecting.label : CONTAINER_STATE[p.state]}
              </dd>
            </div>
            {!simple && (
              <>
                <div>
                  <dt>Repository</dt>
                  <dd className="mono small">{p.repo}</dd>
                </div>
                <div>
                  <dt>Began as</dt>
                  <dd>{p.origin === "clone" ? "A clone" : p.origin === "new" ? "A new repository" : "An existing project"}</dd>
                </div>
              </>
            )}
            <div>
              <dt>Agents</dt>
              <dd className="num">{p.agents}</dd>
            </div>
            {p.memory && !simple && (
              <div>
                <dt>Memory</dt>
                <dd className="mono">{p.memory}</dd>
              </div>
            )}
          </dl>
          {!p.image_current && !absent && <p className="small tone-ask-text">{simple ? "Muxscope was updated: update the machine to use it." : "Muxscope was updated: recreate the machine to run its new image."}</p>}
          {p.unfetched?.length && !simple ? (
            <p className="small muted">
              <GitBranch size={13} aria-hidden /> Not fetched yet: <span className="mono">{p.unfetched.join(", ")}</span>
            </p>
          ) : null}
          {/* A runtime's own error helps; a link's ("event channel closed") is how it reads while it stops. */}
          {machineError(p, !!expecting) && <p className="small tone-alarm-text">{machineError(p, !!expecting)}</p>}
          {job && <JobProgress job={job} onRetry={() => void act(job.kind === "machine_recreate" ? "recreate" : job.kind === "project_create" ? "finish" : "update")} />}
          {absent && !job && (creating ? <p className="small muted">Its machine is being made.</p> : <p className="small tone-alarm-text">Its machine was never finished. Finish creating it, or remove it.</p>)}
          {said && (
            <p className="small muted machine-panel__said" role="status">
              <Check size={13} aria-hidden /> {said}
            </p>
          )}
          <div className="machine-panel__actions">
            {absent ? (
              !creating && (
                <Button size="sm" variant="primary" icon={<Play size={14} />} busy={busy.has(`machine:finish:${project}`)} onClick={() => void act("finish")}>
                  Finish creating
                </Button>
              )
            ) : (
              // As iOS: Start only when stopped, Stop when running or out of reach, neither while a start or stop settles or when unavailable.
              !expecting &&
              (p.state === "stopped" ? (
                <Button size="sm" icon={<Play size={14} />} busy={busy.has(`machine:start:${project}`)} onClick={() => void act("start", `${project} is starting`)}>
                  Start
                </Button>
              ) : p.state === "running" || p.state === "unreachable" ? (
                <Button size="sm" icon={<Square size={14} />} busy={busy.has(`machine:stop:${project}`)} onClick={() => void act("stop", `${project} is stopping`)}>
                  Stop
                </Button>
              ) : null)
            )}
            {!absent && !simple && (p.state === "running" || p.state === "stopped") && (
              <Button size="sm" icon={<Download size={14} />} busy={busy.has(`machine:fetch:${project}`)} onClick={() => void act("fetch")}>
                Fetch branches
              </Button>
            )}
            {!absent && !simple && (
              <Button size="sm" icon={<ArrowUpCircle size={14} />} busy={busy.has(`machine:update:${project}`)} onClick={() => void act("update", `${project}: update muxscope inside done`)}>
                Update Muxscope inside
              </Button>
            )}
            {/* Simple mode recreates only to update an old image, and says so. */}
            {!absent && (!simple || !p.image_current) && (
              <Button size="sm" icon={<RefreshCw size={14} />} busy={busy.has(`machine:recreate:${project}`)} onClick={() => setRecreating(true)}>
                {simple ? "Update the machine" : "Recreate"}
              </Button>
            )}
            <span className="screen__spacer" />
            <Button size="sm" variant="danger" icon={<Trash2 size={14} />} onClick={() => setRemoving(p)}>
              {simple ? "Remove project" : "Remove"}
            </Button>
          </div>
        </>
      )}
      {recreating && p && (
        <ConfirmDialog
          confirmation={{
            // Simple calls it what it is for: updating the machine.
            title: simple ? `Update ${project}?` : `Recreate ${project}?`,
            message: simple
              ? `${running ? "It stops first, so its agents end. " : ""}It starts again with the new version, keeping its conversations and files.`
              : `${running ? "It stops first, so its agents end. " : ""}It starts again on Muxscope's current image, keeping its login, conversations, and clone.`,
            confirm: simple ? (running ? "Stop and update" : "Update") : running ? "Stop and recreate" : "Recreate",
            danger: running,
            onConfirm: () => void act("recreate"),
          }}
          onClose={() => setRecreating(false)}
        />
      )}
      {removing && (
        <RemoveContainerDialog
          project={removing}
          instance={instance}
          onClose={() => setRemoving(undefined)}
          onRemoved={() => {
            // Nothing of it is left to look at: the sheet closes, and its page goes home.
            const route = store.route;
            if (!instance && route.kind !== "home" && "project" in route && route.project === removing.name) store.show({ kind: "home" });
            onClose();
          }}
        />
      )}
    </Dialog>
  );
}

function RemoveContainerDialog({ project, instance, onClose, onRemoved }: { project: ContainerProject; instance?: string; onClose: () => void; onRemoved: () => void }) {
  /** For a folder the person brought: whether it goes too; one Muxscope made always does. */
  const [deleteFolder, setDeleteFolder] = useState(false);
  const [plan, setPlan] = useState<RemovalPlan>();
  const [id, setId] = useState<string>();
  const job = useJob(id);
  const key = `remove:${instance ?? ""}:${project.name}`;
  const busy = useApp((s) => s.sharingBusy.has(key));
  useEffect(() => {
    setPlan(undefined);
    void store.removalPlan("projects", { name: project.name, ...(deleteFolder ? { delete_folder: true } : {}), ...(instance ? { instance } : {}) }, key).then(setPlan);
  }, [deleteFolder]);
  useEffect(() => {
    if (job?.state !== "done") return;
    void store.refreshContainers(instance);
    void store.refreshShares();
    // Done is the end of it: say so and leave what is gone.
    store.showToast(`Removed ${project.name}`);
    onRemoved();
  }, [job?.state]);
  /** Why the worker refused the removal, shown in the dialog. */
  const [refused, setRefused] = useState<string>();
  const remove = async () => {
    if (!plan) return;
    setRefused(undefined);
    const outcome = await store.sharing("projects", "remove", { plan: plan.plan, ...(instance ? { instance } : {}) }, key, undefined, 60, true);
    if (outcome.kind !== "done") return setRefused(outcome.kind === "uncertain" ? `${outcome.message} It may have started; look before trying again.` : outcome.message);
    setId(jobId(outcome));
  };
  return (
    <Dialog
      title={`Remove ${project.name}’s machine?`}
      onClose={job?.state === "done" ? onRemoved : onClose}
      footer={
        job ? (
          <Button onClick={job.state === "done" ? onRemoved : onClose}>{job.state === "running" ? "Close, it keeps going" : "Done"}</Button>
        ) : (
          <>
            <Button onClick={onClose}>Cancel</Button>
            <Button variant="danger" busy={busy} disabled={!plan} onClick={() => void remove()}>
              {plan?.warnings.length ? "Remove and lose it" : "Remove"}
            </Button>
          </>
        )
      }
    >
      {job ? (
        <JobProgress job={job} />
      ) : (
        <>
          {/* A folder the person brought is theirs to keep; its words toggle it as well as the switch. */}
          {plan?.folderOptional && plan.folder && (
            <label className="setting setting--toggle">
              <span className="setting__text">
                <strong>Also delete {shortPath(plan.folder)}</strong>
                <span className="small muted">You brought this folder: it stays unless you say so.</span>
              </span>
              <Switch checked={deleteFolder} label={`Also delete ${shortPath(plan.folder)}`} onChange={setDeleteFolder} />
            </label>
          )}
          {!plan && <SkeletonRows count={2} label="Planning" />}
          {plan && (
            <ul className="confirm__items">
              {plan.lines
                .filter((line) => !plan.warnings.includes(line))
                .map((line, i) => (
                  <li key={i}>{line}</li>
                ))}
            </ul>
          )}
          {/* What would be lost, before Remove. */}
          {plan?.warnings.map((warning, i) => (
            <p key={i} className="small tone-alarm-text remove__lost" role="alert">
              {warning}
            </p>
          ))}
          {refused && (
            <p className="small tone-alarm-text" role="alert">
              {refused}
            </p>
          )}
        </>
      )}
    </Dialog>
  );
}

// MARK: New container project

export type ContainerFrom = "existing" | "new" | "clone";

/**
 * Makes a container project: an existing project run in a container, or a new
 * or cloned repository; the admin also picks whose. Its job shows each step,
 * and a folder that is not a git repository is asked about, never made one unasked.
 */
export function ContainerDialog({ existing, folder, onClose }: { existing?: string; folder?: string; onClose: () => void }) {
  const admin = useApp((s) => s.state.admin);
  const people = useApp((s) => s.state.people ?? NOBODY);
  const instances = useApp((s) => s.instances);
  const [from, setFrom] = useState<ContainerFrom>(existing ? "existing" : "new");
  // Simple mode: a name, or a Git URL instead; no folder of one's own, and only one's own project.
  const simple = useApp((s) => s.simple) && !existing;
  const [instance, setInstance] = useState("");
  const [name, setName] = useState("");
  const [url, setUrl] = useState("");
  // A provider's project source being picked from, and the item picked: made as a clone of its URL.
  const [source, setSource] = useState<string>();
  const [picked, setPicked] = useState<ProviderItem>();
  const providers = useApp((s) => s.state.providers);
  // One's own providers clone for oneself: none for another person's project.
  const sources = useMemo(() => (existing || instance ? [] : projectSources(providers ?? [])), [providers, existing, instance]);
  const sourceLabel = sources.find((o) => o.provider === source)?.label;
  useEffect(() => {
    if (source && !sourceLabel) setSource(undefined);
  }, [source, sourceLabel]);
  const choose = (next: ContainerFrom, provider?: string) => {
    setFrom(next);
    if (provider !== source || !provider) {
      setSource(provider);
      setPicked(undefined);
      setUrl("");
    }
  };
  // A project's own folder, as people type it, when its page knows no other.
  const [path, setPath] = useState(folder ?? (existing ? `~/projects/${existing}` : ""));
  const [askGit, setAskGit] = useState<string>();
  /** Why the worker refused it, said where the person is: a toast sits under an open dialog. */
  const [refused, setRefused] = useState<string>();
  const [id, setId] = useState<string>();
  const job = useJob(id);
  const busy = useApp((s) => s.sharingBusy.has("create"));
  // Changing what to make clears an earlier refusal.
  useEffect(() => setRefused(undefined), [from, path, name, url, instance, source]);
  useEffect(() => {
    if (admin && !instances) void store.refreshInstances();
  }, [admin]);
  const others = admin ? (instances ?? []).map((i) => ({ name: i.name, display: i.display_name })) : [];
  const me = people.find((p) => p.me);
  const cloneAs = name.trim() || cloneName(url);
  const typed = from === "new" ? name.trim() : from === "clone" ? cloneAs : folderName(path);
  // What the worker makes of it: it folds the name the same way and is the one rule.
  const folded = machineName(typed);
  const target = from === "existing" ? path.trim() : (folded ?? typed);
  const ready = from === "existing" ? !!path.trim() : from === "new" ? !!folded : !!url.trim() && !!folded;
  const request = (makeGit = false) => ({
    ...(instance ? { instance } : {}),
    from: from === "existing" ? { existing: path.trim() } : from === "new" ? { new: name.trim() } : { clone: url.trim(), ...(name.trim() ? { name: name.trim() } : {}) },
    ...(makeGit ? { make_git: true } : {}),
  });
  const create = async (makeGit = false) => {
    setAskGit(undefined);
    setRefused(undefined);
    const outcome = await store.sharing("projects", "create", request(makeGit), "create", undefined, 60, true);
    if (outcome.kind === "failed" && outcome.reason === "not_git") return setAskGit(outcome.message);
    // Said once, in the dialog, not again in a toast over it.
    if (outcome.kind !== "done") store.dismissToast();
    if (outcome.kind !== "done") return setRefused(outcome.kind === "uncertain" ? `${outcome.message} It may or may not have happened; look before trying again.` : outcome.message);
    setId(jobId(outcome));
  };
  useEffect(() => {
    if (job?.state !== "done") return;
    void store.refreshContainers(instance || undefined);
    if (instance) void store.refreshInstances();
    store.showToast(`${job.target} runs in its machine`);
  }, [job?.state]);
  return (
    <Dialog
      title={existing ? `Run ${existing} in a container` : "New project"}
      onClose={onClose}
      footer={
        job ? (
          <Button variant={job.state === "done" ? "primary" : "secondary"} onClick={onClose}>
            {job.state === "running" ? "Close, it keeps going" : "Done"}
          </Button>
        ) : askGit ? (
          <>
            <Button onClick={() => setAskGit(undefined)}>Cancel</Button>
            <Button variant="primary" busy={busy} icon={<FolderGit2 size={14} />} onClick={() => void create(true)}>
              Make it a git repository
            </Button>
          </>
        ) : (
          <>
            <Button onClick={onClose}>Cancel</Button>
            <Button variant="primary" busy={busy} disabled={!ready} onClick={() => void create()}>
              {existing ? "Run in a container" : "Create"}
            </Button>
          </>
        )
      }
    >
      {job ? (
        <>
          <p className="small muted">
            <span className="mono">{job.target || target}</span>
            {job.instance && instance ? ` for ${others.find((o) => o.name === instance)?.display ?? instance}` : ""}
          </p>
          <JobProgress job={job} onRetry={() => void create()} retrying={busy} />
        </>
      ) : askGit ? (
        <div className="ask-git">
          <p>{askGit}</p>
          <p className="small muted">Making it one runs git init and commits what is there, once. Nothing else changes in the folder.</p>
        </div>
      ) : (
        <>
          {/* One's own project runs in one's own machine; the admin picks whose for a new one. */}
          {admin && !existing && !simple && others.length > 0 && (
            <label className="field">
              <span className="field__label">Whose</span>
              <select className="setting__select" value={instance} onChange={(e) => setInstance(e.target.value)} aria-label="Whose project">
                <option value="">{me ? `${me.display_name} (you)` : "Yours"}</option>
                {others.map((o) => (
                  <option key={o.name} value={o.name}>
                    {o.display}
                  </option>
                ))}
              </select>
            </label>
          )}
          {!existing && !simple && (
            <Segmented
              label="Start from"
              value={source ? `source:${source}` : from}
              onChange={(v) => (v.startsWith("source:") ? choose("clone", v.slice("source:".length)) : choose(v as ContainerFrom))}
              options={[
                { value: "new", label: "Empty" },
                { value: "clone", label: "Clone URL" },
                ...sources.map((o) => ({ value: `source:${o.provider}`, label: o.label })),
                { value: "existing", label: "Existing folder" },
              ]}
            />
          )}
          {from === "existing" && (
            <label className="field">
              <span className="field__label">Folder</span>
              <input value={path} onChange={(e) => setPath(e.target.value)} placeholder="~/projects/notes" aria-label="Folder" spellCheck={false} autoComplete="off" autoCapitalize="none" autoCorrect="off" autoFocus={!existing && finePointer()} className="mono" />
              <span className={cx("field__help", typed && !folded && "is-error")}>
                {typed && !folded
                  ? "Its folder name has no letters or digits a project name can use."
                  : `A git repository. Its host conversations stay on the computer; new agents start in the machine${folded && folded !== typed ? `, ${folded}` : ""}.`}
              </span>
            </label>
          )}
          {from === "clone" && source && sourceLabel && (
            <>
              <SourcePicker
                provider={source}
                label={sourceLabel}
                picked={picked?.id}
                onPick={(item) => {
                  setPicked(item);
                  setUrl(item.clone_url);
                }}
              />
              <span className="field__help">{picked ? <>Clones <span className="mono">{picked.clone_url}</span> with your git credentials.</> : "Pick one to copy."}</span>
            </>
          )}
          {from === "clone" && !source && (
            <label className="field">
              <span className="field__label">Repository URL</span>
              <input value={url} onChange={(e) => setUrl(e.target.value)} placeholder="https://git.example.com/me/shop.git" aria-label="Repository URL" spellCheck={false} autoComplete="off" autoCapitalize="none" autoCorrect="off" inputMode="url" autoFocus={finePointer()} className="mono" />
              <span className="field__help">Cloned with {instance ? "their" : "your"} git credentials.</span>
            </label>
          )}
          {from !== "existing" && (
            <label className="field">
              <span className="field__label">Name</span>
              <input value={name} onChange={(e) => setName(e.target.value)} aria-label="Project name" autoCapitalize="none" autoCorrect="off" placeholder={from === "clone" ? cloneName(url) || "shop" : "groceries"} spellCheck={false} autoComplete="off" autoFocus={from === "new" && finePointer()} className="mono" />
              <span className={cx("field__help", typed && !folded && "is-error")} aria-live="polite">
                {typed && !folded ? "Use some letters or digits." : folded ? `Makes ~/projects/${folded}` : "In ~/projects, under the name you type."}
              </span>
            </label>
          )}
          {simple && (
            <div className="new-project__from">
              {from === "clone" ? (
                <button type="button" className="link-button" onClick={() => choose("new")}>
                  Start an empty project instead
                </button>
              ) : null}
              {(from !== "clone" || source) && (
                <button type="button" className="link-button" onClick={() => choose("clone")}>
                  Copy from a Git URL instead
                </button>
              )}
              {sources
                .filter((o) => o.provider !== source)
                .map((o) => (
                  <button key={o.provider} type="button" className="link-button" onClick={() => choose("clone", o.provider)}>
                    {o.label}
                  </button>
                ))}
            </div>
          )}
          {refused && (
            <p className="field__help is-error container-refused" role="alert">
              {refused}
            </p>
          )}
        </>
      )}
    </Dialog>
  );
}

// MARK: Share sheet

/**
 * Shares one container project, in full: a person and Share; then who has it,
 * each with Remove. Stopping, deleting, and its machine stay the sharer's.
 */
export function ShareSheet({ project, shareable: can, onClose }: { project: string; shareable: boolean; onClose: () => void }) {
  const everyone = useApp((s) => s.state.people ?? NOBODY);
  const people = useMemo(() => shareable([...everyone]), [everyone]);
  const given = useApp((s) => s.state.shares?.given);
  const busy = useApp((s) => s.sharingBusy);
  const [person, setPerson] = useState("");
  useEffect(() => {
    void store.refreshPeople();
    void store.refreshShares();
  }, []);
  const current = (given ?? []).filter((s) => s.project === project);
  // Whom it can go to: those who do not have it yet.
  const choices = people.filter((p) => !current.some((s) => s.person === p.name));
  // Nobody is picked for the person: Share straight away shared with whoever came first, the admin.
  useEffect(() => {
    if (person && !choices.some((p) => p.name === person)) setPerson("");
  }, [choices.length]);
  const [confirm, setConfirm] = useState<Confirmation>();
  const share = async () => {
    const name = people.find((p) => p.name === person)?.display_name ?? person;
    await store.changeShare("share", { project, person }, `Shared ${project} with ${name}`);
  };
  return (
    <Dialog title={<span className="machine-title"><Share2 size={16} aria-hidden /> Share {project}</span>} onClose={onClose} className="share-sheet">
      {!can ? (
        <p className="muted">{ONLY_CONTAINERS}</p>
      ) : (
        <>
          {people.length === 0 ? (
            <p className="muted small">Nobody else is on this computer yet.</p>
          ) : choices.length === 0 ? (
            <p className="muted small">Everyone here has it already.</p>
          ) : (
            <div className="share-sheet__new">
              <label className="field">
                <span className="field__label">Person</span>
                <select className="setting__select" value={person} onChange={(e) => setPerson(e.target.value)} aria-label="Person">
                  <option value="" disabled>
                    Choose a person
                  </option>
                  {choices.map((p) => (
                    <option key={p.name} value={p.name}>
                      {p.display_name}
                      {p.state !== "linked" ? " (not reachable)" : ""}
                    </option>
                  ))}
                </select>
              </label>
              <Button variant="primary" icon={<Share2 size={14} />} busy={busy.has(`share:share:${project}`)} disabled={!person} onClick={() => void share()}>
                Share
              </Button>
            </div>
          )}
          <p className="small muted">They see every chat in it, now and later, and can prompt, answer, interrupt, resume, and start agents there. Stopping, deleting, approvals, and its machine stay yours.</p>
          <h3 className="share-sheet__heading">Shared with</h3>
          {current.length === 0 ? (
            <p className="small muted">Nobody yet.</p>
          ) : (
            <ul className="share-sheet__list" aria-label="Shared with">
              {current.map((s) => (
                <li key={s.id} className="share-sheet__row">
                  <UserRound size={15} aria-hidden />
                  <span className="share-sheet__name">{s.name}</span>
                  <span className="screen__spacer" />
                  <Button size="sm" variant="ghost" label={`Stop sharing with ${s.name}`} icon={<X size={14} />} busy={busy.has(`share:unshare:${s.id}`)} onClick={() => setConfirm(unshareConfirmation(s))} />
                </li>
              ))}
            </ul>
          )}
        </>
      )}
      {confirm && <ConfirmDialog confirmation={confirm} onClose={() => setConfirm(undefined)} />}
    </Dialog>
  );
}

/** Asks before a share ends, as iOS does. */
export function unshareConfirmation(share: Share): Confirmation {
  return {
    title: `Stop sharing ${share.project} with ${share.name}?`,
    message: "Its chats go from their devices at once. A turn they started runs on.",
    confirm: "Remove",
    danger: true,
    onConfirm: () => void store.changeShare("unshare", { id: share.id }, `${share.project} is no longer shared with ${share.name}`),
  };
}

/** Asks before leaving a project another person shares, as iOS does. */
export function leaveConfirmation(share: Pick<ReceivedShare, "id" | "project" | "by">, leave: (id: string, by: string) => Promise<void>): Confirmation {
  return {
    title: `Leave ${share.project}?`,
    message: `Its chats go from your devices. ${share.by} can share it again.`,
    confirm: "Leave",
    danger: true,
    onConfirm: () => void leave(share.id, share.by),
  };
}

/** Leaves a project someone shares with this person: its chats go from their apps. */
export function useLeave(): (id: string, by: string) => Promise<void> {
  return async (id, by) => {
    const share = store.state.shares?.received.find((r) => r.id === id);
    const outcome = await store.changeShare("leave", { id }, `Left ${by}’s ${share?.project ?? "project"}`);
    if (outcome.kind === "done" && store.route.kind !== "home") store.show({ kind: "home" });
  };
}

/** The received share of a project group. */
export function useReceived(group?: string) {
  return useApp((s) => (group ? s.state.shares?.received.find((r) => r.group === group) : undefined));
}

export function LeaveButton({ id, by, project, compact }: { id: string; by: string; project: string; compact?: boolean }) {
  const leave = useLeave();
  const busy = useApp((s) => s.sharingBusy.has(`share:leave:${id}`));
  const [confirm, setConfirm] = useState<Confirmation>();
  return (
    <>
      <Button size="sm" variant="ghost" icon={<LogOut size={14} />} label={compact ? `Leave ${by}’s project` : undefined} busy={busy} onClick={() => setConfirm(leaveConfirmation({ id, by, project }, leave))}>
        {compact ? undefined : "Leave"}
      </Button>
      {confirm && <ConfirmDialog confirmation={confirm} onClose={() => setConfirm(undefined)} />}
    </>
  );
}

/** Settings → Sharing: what others share with this person, with Leave, and what this person shares, with Remove. */
export function Shares() {
  const shares = useApp((s) => s.state.shares);
  const groups = useApp((s) => s.state.groups);
  const online = useApp((s) => s.link.kind === "online");
  const busy = useApp((s) => s.sharingBusy);
  const leave = useLeave();
  const [confirm, setConfirm] = useState<Confirmation>();
  useEffect(() => {
    if (online) void store.refreshShares();
  }, [online]);
  const received = shares?.received ?? [];
  const given = [...(shares?.given ?? [])].sort((a, b) => a.project.localeCompare(b.project) || a.name.localeCompare(b.name));
  return (
    <main className="screen screen--shares" aria-label="Sharing">
      <header className="screen__head">
        <h1>Sharing</h1>
      </header>
      <div className="screen__body">
        {!shares ? (
          <SkeletonRows count={3} />
        ) : (
          <>
            <section className="panel" aria-label="Shared with me">
              <h2>Shared with me</h2>
              {received.length === 0 ? (
                <p className="small muted">Nobody shares a project with you yet.</p>
              ) : (
                <ul className="share-sheet__list">
                  {received.map((r) => {
                    const project = r.group ? groups[r.group]?.name : undefined;
                    return (
                      <li key={r.id} className="share-sheet__row">
                        <UserRound size={15} aria-hidden />
                        <span className="share-sheet__name">
                          {project ? <a href={`#/project/${encodeURIComponent(project)}`}>{r.project}</a> : r.project}
                          <span className="small muted">
                            {" "}
                            Shared by {r.by}
                            {r.state === "linked" ? "" : " · not reachable"}
                          </span>
                        </span>
                        <span className="screen__spacer" />
                        <Button size="sm" variant="ghost" icon={<LogOut size={14} />} busy={busy.has(`share:leave:${r.id}`)} onClick={() => setConfirm(leaveConfirmation(r, leave))}>
                          Leave
                        </Button>
                      </li>
                    );
                  })}
                </ul>
              )}
            </section>
            <section className="panel" aria-label="Shared by me">
              <h2>Shared by me</h2>
              {given.length === 0 ? (
                <p className="small muted">Share a container project from its menu.</p>
              ) : (
                <ul className="share-sheet__list">
                  {given.map((g) => (
                    <li key={g.id} className="share-sheet__row">
                      <UserRound size={15} aria-hidden />
                      <span className="share-sheet__name">
                        {g.name}
                        <span className="small muted"> {g.project}</span>
                      </span>
                      <span className="screen__spacer" />
                      <Button size="sm" variant="ghost" busy={busy.has(`share:unshare:${g.id}`)} onClick={() => setConfirm(unshareConfirmation(g))}>
                        Remove
                      </Button>
                    </li>
                  ))}
                </ul>
              )}
            </section>
          </>
        )}
      </div>
      {confirm && <ConfirmDialog confirmation={confirm} onClose={() => setConfirm(undefined)} />}
    </main>
  );
}

/** Settings' Sharing row: the screen of every share. */
export function SharingRow() {
  return (
    <div className="setting">
      <Share2 size={18} aria-hidden />
      <div className="setting__text">
        <strong>Sharing</strong>
        <span className="small muted">Projects shared with you, and those you share.</span>
      </div>
      <Button size="sm" onClick={() => store.show({ kind: "sharing" })}>
        Open
      </Button>
    </div>
  );
}

// MARK: Settings rows

/** Settings' People row (admin): the screen of everyone's Muxscope. */
export function PeopleRow() {
  const people = useApp((s) => s.state.people ?? NOBODY);
  const others = people.filter((p) => !p.me);
  return (
    <div className="setting">
      <UsersRound size={18} aria-hidden />
      <div className="setting__text">
        <strong>People</strong>
        <span className="small muted">{others.length ? `${others.map((p) => p.display_name).join(", ")}: their Muxscope, projects, and pairing codes.` : "Give someone their own Muxscope on this computer."}</span>
      </div>
      <Button size="sm" onClick={() => store.show({ kind: "people" })}>
        Open
      </Button>
    </div>
  );
}

const LOGIN_TONE: Record<LoginTarget["state"], string> = { waiting: "muted", ready: "muted", active: "tone-live-text", refused: "tone-alarm-text", error: "tone-alarm-text" };
const LOGIN_LABEL: Record<LoginTarget["state"], string> = { waiting: "Waiting", ready: "Ready", active: "Active", refused: "Refused a caller", error: "Error" };
const REFRESH_LABEL: Record<string, string> = { ok: "last refresh worked", running: "refreshing now", failed: "the last refresh failed" };

/** Settings' Claude login (admin): the source's expiry and refresh, and each target's state and use; never a token. */
export function ClaudeLoginPanel() {
  const login = useApp((s) => s.claudeLogin);
  const error = useApp((s) => s.claudeLoginError);
  const people = useApp((s) => s.state.people ?? NOBODY);
  const online = useApp((s) => s.link.kind === "online");
  useEffect(() => {
    if (online) void store.refreshClaudeLogin();
  }, [online]);
  const displayOf = (name: string) => people.find((p) => p.name === name)?.display_name ?? name;
  const source = login?.source;
  return (
    <section className="panel" aria-label="Claude login">
      <h2>Claude login</h2>
      <div className="setting">
        <KeyRound size={18} aria-hidden />
        <div className="setting__text">
          <strong>Your Claude login</strong>
          <span className={cx("small", source && (!source.present || source.refresh === "failed") ? "tone-alarm-text" : "muted")}>
            {!login
              ? error ?? "Reading…"
              : login.unavailable || !source
                ? "The Claude proxy isn’t running: people and machines keep their own logins."
                : !source.present
                  ? "Missing on this computer: sign in to Claude here."
                  : `Access expires ${source.expires_ms ? until(source.expires_ms) : "at an unknown time"}${source.refresh ? `; ${REFRESH_LABEL[source.refresh]}` : ""}${source.refreshed_ms ? `, ${relative(source.refreshed_ms)} ago` : ""}. Your own Claude refreshes it.`}
          </span>
        </div>
        <Button size="sm" variant="ghost" label="Refresh" icon={<RotateCw size={14} />} onClick={() => void store.refreshClaudeLogin()} />
      </div>
      {login && login.targets.length > 0 && (
        <ul className="login-targets" aria-label="Claude login targets">
          {login.targets.map((t) => (
            <li key={t.id}>
              {t.kind === "machine" ? <Box size={14} aria-hidden /> : <UserRound size={14} aria-hidden />}
              <span className="mono">{targetName(t, displayOf)}</span>
              <span className="screen__spacer" />
              {t.requests > 0 && (
                <span className="small muted mono" title={`${t.input_tokens} tokens in, ${t.output_tokens} out`}>
                  {t.requests} req · {tokens(t.input_tokens)}/{tokens(t.output_tokens)}
                </span>
              )}
              {t.last_used_ms !== undefined && <span className="small muted">{relative(t.last_used_ms)}</span>}
              <span className={cx("small", LOGIN_TONE[t.state])} title={t.error}>
                {LOGIN_LABEL[t.state]}
              </span>
            </li>
          ))}
        </ul>
      )}
      <p className="small muted">Machines and people use it through a proxy here; the tokens never leave this computer.</p>
    </section>
  );
}

// MARK: Project actions

/** The project screen's container and share buttons: Share and Machine for one's own container project, Run in a container otherwise; a shared one's sharer and Leave. */
export function ProjectSharing({ project, folder, group, machine, sharedBy }: { project: string; folder?: string; group?: string; machine?: AgentMachine; sharedBy?: string }) {
  const [panel, setPanel] = useState(false);
  const [sheet, setSheet] = useState(false);
  const [container, setContainer] = useState(false);
  const received = useReceived(group);
  // One's own container project has its Machine sheet, made or not.
  const recorded = useApp((s) => s.containers[""]?.find((p) => p.name === project)?.state);
  if (sharedBy) {
    return (
      <>
        {received && <SharedMark shared={{ by: received.by, state: received.state }} />}
        {received && <LeaveButton id={received.id} by={received.by} project={received.project} />}
      </>
    );
  }
  return (
    <>
      {machine || recorded ? (
        <>
          <Button variant="ghost" icon={<Container size={16} />} onClick={() => setPanel(true)}>
            Machine
          </Button>
          {(machine || recorded !== "absent") && (
            <Button variant="ghost" icon={<Share2 size={16} />} onClick={() => setSheet(true)}>
              Share
            </Button>
          )}
        </>
      ) : (
        <Button variant="ghost" icon={<Container size={16} />} onClick={() => setContainer(true)}>
          Run in a container
        </Button>
      )}
      {panel && <MachinePanel project={project} onClose={() => setPanel(false)} />}
      {sheet && <ShareSheet project={project} shareable onClose={() => setSheet(false)} />}
      {container && <ContainerDialog existing={project} folder={folder} onClose={() => setContainer(false)} />}
    </>
  );
}

/**
 * How a project's New agent or + behaves: one's own opens the usual dialog
 * (`own`); a shared one starts an agent at the sharer's while their Muxscope is
 * linked (`start`), and offers nothing while it is out of reach or not known yet.
 */
export function useSharedStart(group?: { id: string; name: string; sharedBy?: string }): { own: true } | { own: false; start?: () => void } {
  const state = useApp((s) => {
    if (!group?.sharedBy) return undefined;
    const received = s.state.shares?.received.find((r) => r.group === group.id);
    if (received) return received.state;
    return Object.values(s.state.topics).find((t) => t.group === group.id && t.shared)?.shared?.state;
  });
  if (!group?.sharedBy) return { own: true };
  if (state !== "linked") return { own: false };
  return { own: false, start: () => void store.createAgent({ project: group.name, cwd: "", group: group.id }) };
}
