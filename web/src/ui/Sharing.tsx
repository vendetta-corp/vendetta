// Sandbox projects and shares: the sandbox panel, new sandbox projects
// with their jobs, and the marks shared chats carry (docs/app-protocol.md).
import { ArrowLeftRight, ArrowUpCircle, Check, Container, Download, FolderGit2, GitBranch, LogOut, Play, RefreshCw, RotateCw, Share2, Square, Trash2, X } from "lucide-react";
import qrcode from "qrcode-generator";
import { type ReactNode, useEffect, useMemo, useState } from "react";
import type { AgentSandbox } from "../kit/models";
import { shortPath } from "../kit/launch";
import {
  type SandboxHost,
  type SandboxProject,
  type Job,
  type Person,
  type RemovalPlan,
  type SharedFrom,
  type ShareTo,
  type Share,
  type ReceivedShare,
  cloneName,
  inputBlocked,
  jobSteps,
  sharedWith,
  folderName,
  sandboxName,
  plainJobFailure,
  sandboxError,
  shownSandboxState,
} from "../kit/sharing";
import * as kit from "../kit/rust";
import { type ProviderItem } from "../kit/providers";
import { type UiContribution } from "../kit/ui";
import { type RequestOutcome, store, useApp } from "../model/store";
import { Button, type Confirmation, ConfirmDialog, Dialog, type MenuItem, Segmented, SkeletonRows, Spinner, Switch, cx } from "./common";
import { finePointer } from "./viewport";
import { SourcePicker } from "./Connections";
import { SizeSteppers } from "./VmSizes";
import { KIND_WORDS, type Sizes, budgetLine, cannotRun, changedSize, startSizes } from "../kit/hosts";
import { UiIcon } from "./plugin/icons";
import { useSlot } from "./plugin/slots";
import { ShareProject } from "./People";

// MARK: Marks

/** A chat or project another person shares: "⇄ Georgi", dimmed while their Vendetta is out of reach. */
export function SharedMark({ shared, className }: { shared?: SharedFrom; className?: string }) {
  if (!shared) return null;
  const down = shared.state !== "linked";
  const title = kit.sharingAccessibility(shared.by, !down);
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
const NO_HOSTS: readonly SandboxHost[] = [];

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
export function useJob(id?: string): Job | undefined {
  return useApp((s) => (id ? s.state.jobs?.find((j) => j.id === id) : undefined));
}

export const jobId = (outcome: RequestOutcome): string | undefined => (outcome.kind === "done" ? store.jobOf(outcome.value)?.id ?? jobRef(outcome.value) : undefined);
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

// MARK: Sandbox panel

/** A sandbox project's sandbox: its state and what can be done to it. Another person's opens from People, never their chats. */
export function SandboxPanel({ project, instance, owner, onClose }: { project: string; instance?: string; owner?: string; onClose: () => void }) {
  const list = useApp((s) => s.sandboxes[instance ?? ""]);
  const hosts = useApp((s) => s.sandboxHosts[instance ?? ""]) ?? NO_HOSTS;
  const error = useApp((s) => s.sandboxesError);
  const busy = useApp((s) => s.sharingBusy);
  const p = list?.find((x) => x.name === project);
  const [id, setId] = useState<string>();
  const [recreating, setRecreating] = useState(false);
  /** What the last fetch said, shown here rather than in a toast behind the panel. */
  const [said, setSaid] = useState<string>();
  // Simple mode: its state, agents, Start or Stop, Remove, and Update once its image is old.
  const simple = useApp((s) => s.simple);
  /** The project being removed, as it was: once it goes from the list, its removal still shows. */
  const [removing, setRemoving] = useState<SandboxProject>();
  const own = useJob(id);
  const jobs = useApp((s) => s.state.jobs);
  // A recreate or every sandbox's update started elsewhere (another device, the worker after an install) shows here too.
  const job = own ?? jobs?.find((j) => j.state === "running" && ((j.kind === "sandbox_recreate" && j.target === project && (j.person ?? "") === (instance ?? "")) || (j.kind === "sandboxes_update" && !instance)));
  useEffect(() => {
    void store.refreshSandboxes(instance);
  }, [instance]);
  /** What an action or job asked of the sandbox, shown plainly until the list agrees, as the worker's list lags. */
  const [expecting, setExpecting] = useState<{ state: "running" | "stopped"; label: string; until: number }>();
  const expect = (state: "running" | "stopped") => setExpecting({ state, label: kit.sandboxChangeLabel(state === "running" ? "starting" : "stopping"), until: Date.now() + 45_000 });
  useEffect(() => {
    if (!job || job.state === "running") return;
    void store.refreshSandboxes(instance);
    // A recreated sandbox starts again; a job that failed leaves it as the list says.
    if (job.state === "done" && job.kind === "sandbox_recreate") expect("running");
  }, [job?.state]);
  useEffect(() => {
    if (!expecting) return;
    if (p?.state === expecting.state || Date.now() > expecting.until) return setExpecting(undefined);
    const timer = setTimeout(() => void store.refreshSandboxes(instance), 1500);
    return () => clearTimeout(timer);
  }, [expecting, p?.state, list]);
  const args = (extra: Record<string, unknown> = {}) => ({ name: project, ...(instance ? { person: instance } : {}), ...extra });
  const act = async (action: string, done?: string) => {
    // Recreate was confirmed, its stopping included.
    const extra = action === "recreate" ? { stop: true } : {};
    const outcome = await store.sharing("projects", action, args(extra), `sandbox:${action}:${project}`, done, action === "recreate" || action === "update" ? 60 : 45);
    const started = jobId(outcome);
    if (started) setId(started);
    if (outcome.kind === "done" && (action === "start" || action === "stop")) expect(action === "start" ? "running" : "stopped");
    // Fetch says what it brought over, in the worker's words, in the panel, as on iOS.
    if (outcome.kind === "done" && action === "fetch") {
      const text = (outcome.value as { said?: unknown } | undefined)?.said;
      setSaid(typeof text === "string" && text.trim() ? text.trim() : "Fetched");
    }
    void store.refreshSandboxes(instance);
  };
  // As asked while the list catches up: Stop right after Start, Start right after Stop.
  const running = expecting ? expecting.state === "running" : p?.state === "running";
  // A recorded project with no sandbox is being made while its create runs; else it was never finished.
  const creating = useApp((s) => !!s.state.jobs?.some((j) => j.kind === "project_create" && j.state === "running" && j.target === project && (j.person ?? "") === (instance ?? "")));
  // Being made again on a new image: it reads updating, never absent or unavailable meanwhile, and offers nothing until it runs.
  const state = p && shownSandboxState(p, jobs, instance);
  const updating = state === "updating";
  const absent = state === "absent";
  useEffect(() => {
    if (!updating) return;
    const timer = setInterval(() => void store.refreshSandboxes(instance), 3000);
    return () => clearInterval(timer);
  }, [updating, instance]);
  return (
    <Dialog title={<span className="sandbox-title"><Container size={16} aria-hidden /> {owner ? `${owner}’s ${project}` : project}</span>} onClose={onClose} className="sandbox-panel">
      {!list && !error && <SkeletonRows count={2} label="Loading the sandbox" />}
      {error && !list && <p className="tone-alarm-text small">{error}</p>}
      {list && !p && !removing && <p className="muted">{project} isn’t a sandbox project.</p>}
      {p && state && (
        <>
          <dl className="facts">
            <div>
              <dt>Sandbox</dt>
              <dd className={cx(expecting || updating ? "muted" : running ? "tone-live-text" : state === "stopped" ? "muted" : "tone-alarm-text")} aria-live="polite">
                {expecting ? expecting.label : kit.sandboxStateLabel(state)}
              </dd>
            </div>
            {/* Where it runs: a host by name; this host said only where hosts are set up. */}
            {(p.host || hosts.length > 0) && (
              <div>
                <dt>Runs on</dt>
                <dd>{p.host || "This host"}</dd>
              </div>
            )}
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
          {updating && (
            <section className="sandbox-panel__updating" aria-label="Updating">
              {job ? (
                <JobProgress job={job} />
              ) : (
                <p className="small muted" role="status">
                  <Spinner size={13} label="Updating" /> Its sandbox is being made again.
                </p>
              )}
              <p className="small muted">It moves to the new image; its volumes and clone stay. Its conversations resume once it runs.</p>
            </section>
          )}
          {!p.image_current && !absent && !updating && <p className="small tone-ask-text">{simple ? "Vendetta was updated: update the sandbox to use it." : "Vendetta was updated: recreate the sandbox to run its new image."}</p>}
          {p.unfetched?.length && !simple ? (
            <p className="small muted">
              <GitBranch size={13} aria-hidden /> Not fetched yet: <span className="mono">{p.unfetched.join(", ")}</span>
            </p>
          ) : null}
          {/* A runtime's own error helps; a link's ("event channel closed") is how it reads while it stops. */}
          {sandboxError({ ...p, state }, !!expecting) && <p className="small tone-alarm-text">{sandboxError({ ...p, state }, !!expecting)}</p>}
          {job && !updating && <JobProgress job={job} onRetry={job.kind === "sandboxes_update" ? undefined : () => void act(job.kind === "sandbox_recreate" ? "recreate" : job.kind === "project_create" ? "finish" : "update")} />}
          {absent && !job && (creating ? <p className="small muted">Its sandbox is being made.</p> : <p className="small tone-alarm-text">Its sandbox was never finished. Finish creating it, or remove it.</p>)}
          {said && (
            <p className="small muted sandbox-panel__said" role="status">
              <Check size={13} aria-hidden /> {said}
            </p>
          )}
          {!updating && (
          <div className="sandbox-panel__actions">
            {absent ? (
              !creating && (
                <Button size="sm" variant="primary" icon={<Play size={14} />} busy={busy.has(`sandbox:finish:${project}`)} onClick={() => void act("finish")}>
                  Finish creating
                </Button>
              )
            ) : (
              // As iOS: Start only when stopped, Stop when running or out of reach, neither while a start or stop settles or when unavailable.
              !expecting &&
              (state === "stopped" ? (
                <Button size="sm" icon={<Play size={14} />} busy={busy.has(`sandbox:start:${project}`)} onClick={() => void act("start", `${project} is starting`)}>
                  Start
                </Button>
              ) : state === "running" || state === "unreachable" ? (
                <Button size="sm" icon={<Square size={14} />} busy={busy.has(`sandbox:stop:${project}`)} onClick={() => void act("stop", `${project} is stopping`)}>
                  Stop
                </Button>
              ) : null)
            )}
            {!absent && !simple && (state === "running" || state === "stopped") && (
              <Button size="sm" icon={<Download size={14} />} busy={busy.has(`sandbox:fetch:${project}`)} onClick={() => void act("fetch")}>
                Fetch branches
              </Button>
            )}
            {!absent && !simple && (
              <Button size="sm" icon={<ArrowUpCircle size={14} />} busy={busy.has(`sandbox:update:${project}`)} onClick={() => void act("update", `${project}: update vendetta inside done`)}>
                Update Vendetta inside
              </Button>
            )}
            {/* Simple mode recreates only to update an old image, and says so. */}
            {!absent && (!simple || !p.image_current) && (
              <Button size="sm" icon={<RefreshCw size={14} />} busy={busy.has(`sandbox:recreate:${project}`)} onClick={() => setRecreating(true)}>
                {simple ? "Update the sandbox" : "Recreate"}
              </Button>
            )}
            <span className="screen__spacer" />
            <Button size="sm" variant="danger" icon={<Trash2 size={14} />} onClick={() => setRemoving(p)}>
              {simple ? "Remove project" : "Remove"}
            </Button>
          </div>
          )}
        </>
      )}
      {recreating && p && (
        <ConfirmDialog
          confirmation={{
            // Simple calls it what it is for: updating the sandbox.
            title: simple ? `Update ${project}?` : `Recreate ${project}?`,
            message: simple
              ? `${running ? "It stops first, so its agents end. " : ""}It starts again with the new version, keeping its conversations and files.`
              : `${running ? "It stops first, so its agents end. " : ""}It starts again on Vendetta's current image, keeping its login, conversations, and clone.`,
            confirm: simple ? (running ? "Stop and update" : "Update") : running ? "Stop and recreate" : "Recreate",
            danger: running,
            onConfirm: () => void act("recreate"),
          }}
          onClose={() => setRecreating(false)}
        />
      )}
      {removing && (
        <RemoveSandboxDialog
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

function RemoveSandboxDialog({ project, instance, onClose, onRemoved }: { project: SandboxProject; instance?: string; onClose: () => void; onRemoved: () => void }) {
  /** For a folder the person brought: whether it goes too; one Vendetta made always does. */
  const [deleteFolder, setDeleteFolder] = useState(false);
  const [plan, setPlan] = useState<RemovalPlan>();
  const [id, setId] = useState<string>();
  const job = useJob(id);
  const key = `remove:${instance ?? ""}:${project.name}`;
  const busy = useApp((s) => s.sharingBusy.has(key));
  useEffect(() => {
    setPlan(undefined);
    void store.removalPlan("projects", { name: project.name, ...(deleteFolder ? { delete_folder: true } : {}), ...(instance ? { person: instance } : {}) }, key).then(setPlan);
  }, [deleteFolder]);
  useEffect(() => {
    if (job?.state !== "done") return;
    void store.refreshSandboxes(instance);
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
    const outcome = await store.sharing("projects", "remove", { plan: plan.plan, ...(instance ? { person: instance } : {}) }, key, undefined, 60, true);
    if (outcome.kind !== "done") return setRefused(outcome.kind === "uncertain" ? `${outcome.message} It may have started; look before trying again.` : outcome.message);
    setId(jobId(outcome));
  };
  return (
    <Dialog
      title={`Remove ${project.name}’s sandbox?`}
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

// MARK: New sandbox project

export type SandboxFrom = "existing" | "new" | "clone";

/**
 * Makes a sandbox project: an existing project run in a sandbox, or a new
 * or cloned repository; the admin also picks whose. Its job shows each step,
 * and a folder that is not a git repository is asked about, never made one unasked.
 */
export function SandboxDialog({ existing, folder, onClose }: { existing?: string; folder?: string; onClose: () => void }) {
  const admin = useApp((s) => s.state.admin);
  const people = useApp((s) => s.state.people ?? NOBODY);
  const overviewPeople = useApp((s) => s.overview?.people);
  const [from, setFrom] = useState<SandboxFrom>(existing ? "existing" : "new");
  // Simple mode: a name, or a Git URL instead; no folder of one's own, and only one's own project.
  const simple = useApp((s) => s.simple) && !existing;
  const [instance, setInstance] = useState("");
  // Where it runs: this host (none) or one of the configured hosts; a person has none.
  const hosts = useApp((s) => (instance ? undefined : s.sandboxHosts[""])) ?? NO_HOSTS;
  const [host, setHost] = useState("");
  useEffect(() => {
    if (!instance && !store.sandboxHosts[""]) void store.refreshSandboxes();
  }, [instance]);
  const onHost = instance || !hosts.some((b) => b.name === host) ? "" : host;
  // Its runtime: one's own project on this host only, outside Simple mode.
  const runtimes = useApp((s) => s.runtimes);
  useEffect(() => {
    if (!simple && !instance) void store.refreshRuntimes();
  }, [simple, instance]);
  const runtimeShown = !simple && !instance && !onHost && !!runtimes && runtimes.runtimes.length > 1;
  const runnable = runtimes?.runtimes.filter((r) => r.available) ?? [];
  const [runtime, setRuntime] = useState<string>();
  const chosenRuntime = runnable.find((r) => r.runtime === runtime) ?? runnable.find((r) => r.default) ?? runnable[0];
  const [sizes, setSizes] = useState<Sizes>(() => startSizes(undefined));
  useEffect(() => setSizes(startSizes(chosenRuntime?.defaults)), [chosenRuntime?.runtime, !!chosenRuntime?.defaults]);
  const vm = runtimeShown && chosenRuntime && chosenRuntime.kind !== "container" ? chosenRuntime : undefined;
  const [name, setName] = useState("");
  const [url, setUrl] = useState("");
  // A `new_project` source being picked from (`plugin/id`), and the item picked: made as a clone of its URL.
  const [source, setSource] = useState<string>();
  const [picked, setPicked] = useState<ProviderItem>();
  const slot = useSlot("new_project");
  // One's own sources clone for oneself: none for another person's project.
  const sources = useMemo(() => (existing || instance ? [] : slot.filter((c) => "action" in c.on).map((c) => ({ key: `${c.plugin}/${c.id}`, contribution: c }))), [slot, existing, instance]);
  const sourceOf = sources.find((o) => o.key === source)?.contribution;
  useEffect(() => {
    if (source && !sourceOf) setSource(undefined);
  }, [source, sourceOf]);
  const choose = (next: SandboxFrom, provider?: string) => {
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
  useEffect(() => setRefused(undefined), [from, path, name, url, instance, source, host, runtime, sizes]);
  useEffect(() => {
    if (admin && !overviewPeople) void store.refreshOverview();
  }, [admin]);
  const others = admin ? (overviewPeople ?? []).filter((p) => p.status !== "setting_up" && p.status !== "removing").map((p) => ({ name: p.name, display_name: p.display_name })) : [];
  const me = people.find((p) => p.me);
  const cloneAs = name.trim() || cloneName(url);
  const typed = from === "new" ? name.trim() : from === "clone" ? cloneAs : folderName(path);
  // What the worker makes of it: it folds the name the same way and is the one rule.
  const folded = sandboxName(typed);
  const target = from === "existing" ? path.trim() : (folded ?? typed);
  const ready = from === "existing" ? !!path.trim() : from === "new" ? !!folded : !!url.trim() && !!folded;
  const request = (makeGit = false) => ({
    ...(instance ? { person: instance } : {}),
    from: from === "existing" ? { existing: path.trim() } : from === "new" ? { new: name.trim() } : { clone: url.trim(), ...(name.trim() ? { name: name.trim() } : {}) },
    ...(makeGit ? { make_git: true } : {}),
    ...(onHost ? { host: onHost } : {}),
    // The default runtime goes unnamed, as `[sandboxes] runtime` takes it anyway.
    ...(runtimeShown && chosenRuntime && !chosenRuntime.default ? { runtime: chosenRuntime.runtime } : {}),
    ...(vm && Object.keys(changedSize(sizes, vm.defaults)).length ? { size: changedSize(sizes, vm.defaults) } : {}),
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
    void store.refreshSandboxes(instance || undefined);
    if (instance) void store.refreshOverview();
    store.showToast(`${job.target} runs in its sandbox`);
  }, [job?.state]);
  return (
    <Dialog
      title={existing ? `Run ${existing} in a sandbox` : "New project"}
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
              {existing ? "Run in a sandbox" : "Create"}
            </Button>
          </>
        )
      }
    >
      {job ? (
        <>
          <p className="small muted">
            <span className="mono">{job.target || target}</span>
            {job.person && instance ? ` for ${others.find((o) => o.name === instance)?.display_name ?? instance}` : ""}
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
          {/* One's own project runs in one's own sandbox; the admin picks whose for a new one. */}
          {admin && !existing && !simple && others.length > 0 && (
            <label className="field">
              <span className="field__label">Whose</span>
              <select className="setting__select" value={instance} onChange={(e) => setInstance(e.target.value)} aria-label="Whose project">
                <option value="">{me ? `${me.display_name} (you)` : "Yours"}</option>
                {others.map((o) => (
                  <option key={o.name} value={o.name}>
                    {o.display_name}
                  </option>
                ))}
              </select>
            </label>
          )}
          {!existing && !simple && (
            <Segmented
              label="Start from"
              value={source ? `source:${source}` : from}
              onChange={(v) => (v.startsWith("source:") ? choose("clone", v.slice("source:".length)) : choose(v as SandboxFrom))}
              options={[
                { value: "new", label: "Empty" },
                { value: "clone", label: "Clone URL" },
                ...sources.map((o) => ({ value: `source:${o.key}`, label: <SourceLabel source={o.contribution} /> })),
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
                  : `A git repository. Its conversations so far stay on this host; new agents start in the sandbox${folded && folded !== typed ? `, ${folded}` : ""}.`}
              </span>
            </label>
          )}
          {from === "clone" && sourceOf && (
            <>
              <SourcePicker
                key={source}
                source={sourceOf}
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
                .filter((o) => o.key !== source)
                .map((o) => (
                  <button key={o.key} type="button" className="link-button" onClick={() => choose("clone", o.key)}>
                    <SourceLabel source={o.contribution} />
                  </button>
                ))}
            </div>
          )}
          {hosts.length > 0 && (
            <label className="field">
              <span className="field__label">Runs on</span>
              <select className="setting__select" value={onHost} onChange={(e) => setHost(e.target.value)} aria-label="Runs on">
                <option value="">This host</option>
                {hosts.map((b) => (
                  <option key={b.name} value={b.name}>
                    {b.name}
                  </option>
                ))}
              </select>
              <span className="field__help">{onHost ? `Its sandbox runs on the host ${onHost}, over SSH.` : "Its sandbox runs on this host."}</span>
            </label>
          )}
          {runtimeShown && runtimes && (
            <div className="field">
              <span className="field__label">Runtime</span>
              {runnable.length > 1 && (
                <select className="setting__select" id="sandbox-runtime" value={chosenRuntime?.runtime ?? ""} onChange={(e) => setRuntime(e.target.value)} aria-label="Runtime">
                  {runnable.map((r) => (
                    <option key={r.runtime} value={r.runtime}>
                      {KIND_WORDS[r.kind]}
                    </option>
                  ))}
                </select>
              )}
              {vm && <SizeSteppers sizes={sizes} onChange={setSizes} prefix="sandbox" />}
              <span className="field__help vm-footer">
                {vm && <span>{vm.kind === "vm" ? "VM: a full VM on this host." : "Micro VM: starts in seconds."}</span>}
                {vm && <span>{budgetLine(runtimes.budget)}</span>}
                {runtimes.runtimes
                  .filter((r) => !r.available)
                  .map((r) => (
                    <span key={r.runtime}>{cannotRun(r)}</span>
                  ))}
              </span>
            </div>
          )}
          {refused && (
            <p className="field__help is-error sandbox-refused" role="alert">
              {refused}
            </p>
          )}
        </>
      )}
    </Dialog>
  );
}

/** A `new_project` source as New project names it: its icon, when it has one, and its label. */
function SourceLabel({ source }: { source: UiContribution }) {
  return source.icon ? (
    <>
      <UiIcon icon={source.icon} size={14} /> {source.label}
    </>
  ) : (
    <>{source.label}</>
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

// MARK: Project actions

/**
 * One's own project's sandbox and share actions, as buttons or as menu
 * items: Share and Sandbox for a sandbox project, Run in a sandbox
 * otherwise; `dialogs` are the sheets they open.
 */
export function useProjectSharing({ project, folder, sandbox }: { project: string; folder?: string; sandbox?: AgentSandbox }): { items: MenuItem[]; dialogs: ReactNode } {
  const [panel, setPanel] = useState(false);
  const [sheet, setSheet] = useState(false);
  const [moving, setMoving] = useState(false);
  // One's own sandbox project has its Sandbox sheet, made or not.
  const recorded = useApp((s) => s.sandboxes[""]?.find((p) => p.name === project)?.state);
  const items: MenuItem[] =
    sandbox || recorded
      ? [
          { label: "Sandbox…", icon: <Container size={15} />, onSelect: () => setPanel(true) },
          ...(sandbox || recorded !== "absent" ? [{ label: "Share", icon: <Share2 size={15} />, onSelect: () => setSheet(true) }] : []),
        ]
      : [{ label: "Run in a sandbox", icon: <Container size={15} />, onSelect: () => setMoving(true) }];
  const dialogs = (
    <>
      {panel && <SandboxPanel project={project} onClose={() => setPanel(false)} />}
      {sheet && <ShareProject project={project} onClose={() => setSheet(false)} />}
      {moving && <SandboxDialog existing={project} folder={folder} onClose={() => setMoving(false)} />}
    </>
  );
  return { items, dialogs };
}

/** The project screen's sandbox and share buttons: Share and Sandbox for one's own sandbox project, Run in a sandbox otherwise; a shared one's sharer and Leave. */
export function ProjectSharing({ project, folder, group, sandbox, sharedBy }: { project: string; folder?: string; group?: string; sandbox?: AgentSandbox; sharedBy?: string }) {
  const received = useReceived(group);
  const own = useProjectSharing({ project, folder, sandbox });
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
      {own.items.map((item) => (
        <Button key={item.label} variant="ghost" icon={item.label === "Share" ? <Share2 size={16} /> : <Container size={16} />} onClick={item.onSelect}>
          {item.label}
        </Button>
      ))}
      {own.dialogs}
    </>
  );
}

/**
 * How a project's New agent or + behaves: one's own opens the usual dialog
 * (`own`); a shared one starts an agent at the sharer's while their Vendetta is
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
