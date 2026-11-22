// People's sheets: Connect a device, Fix an address, Add a person (a name,
// one progress line, then the Connect card), Share a project, Rename, Remove.
import { ChevronRight, Container, Copy, FolderGit2, Plus } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { type Connect, type Overview, type Person } from "../kit/people";
import { type RemovalPlan, validDisplayName, validPersonName } from "../kit/sharing";
import { store, useApp } from "../model/store";
import { Button, Dialog, SkeletonRows, cx } from "./common";
import { ContainerDialog, JobProgress, QrCode, jobId, useJob } from "./Sharing";
import { PersonMark, go } from "./People";
import { finePointer } from "./viewport";

export function copyText(text: string, what: string) {
  void navigator.clipboard?.writeText(text).then(() => store.showToast(`${what} copied`));
}

// MARK: Connect and Fix

/** What a person needs to sign a device in: the address, a code, its QR, and an invite to send. */
function ConnectCard({ display, connect, busy, onNewCode }: { display: string; connect?: Connect; busy: boolean; onNewCode: () => void }) {
  return (
    <div className="connect" aria-label={`Connect ${display}`}>
      <p className="q-caption">On their phone or computer, open the address and enter the code.</p>
      {connect ? (
        <>
          <div className="connect__address">
            <span className="mono">{connect.url}</span>
            <Button size="sm" variant="ghost" label="Copy address" icon={<Copy size={14} />} onClick={() => copyText(connect.url, "Address")} />
          </div>
          <div className="connect__code mono" aria-label="Code">
            {connect.code}
          </div>
          <QrCode text={connect.qr} size={168} />
        </>
      ) : (
        <SkeletonRows count={2} label="Making a code" />
      )}
      <div className="connect__actions">
        <Button busy={busy} onClick={onNewCode}>
          New code
        </Button>
        <Button variant="primary" icon={<Copy size={14} />} disabled={!connect} onClick={() => connect && copyText(connect.invite, "Invite")}>
          Copy invite
        </Button>
      </div>
      {connect?.fallbackUrl && (
        <p className="q-caption">
          Until the address is live, {display} can use <span className="mono">{connect.fallbackUrl}</span>
        </p>
      )}
      <p className="q-caption">Their device needs your tailnet: invite {display} in Tailscale first.</p>
    </div>
  );
}

export function ConnectDialog({ person, onClose }: { person: Person; onClose: () => void }) {
  const [connect, setConnect] = useState<Connect>();
  const busy = useApp((s) => s.sharingBusy.has(`connect:${person.name}`));
  const make = async () => {
    const c = await store.connectPerson(person.name);
    if (c) setConnect(c);
  };
  useEffect(() => {
    void make();
  }, []);
  return (
    <Dialog title="Connect a device" onClose={onClose} className="connect-dialog">
      <ConnectCard display={person.display} connect={connect} busy={busy} onNewCode={() => void make()} />
    </Dialog>
  );
}

export function FixDialog({ person, onClose }: { person: Person; onClose: () => void }) {
  const fix = person.fix;
  return (
    <Dialog title={fix?.title ?? `Fix ${person.display}’s address`} onClose={onClose} className="fix-dialog">
      <p className="q-caption mono">{person.address.url}</p>
      <div className="q-group">
        {(fix?.steps ?? []).map((s, i) => (
          <div key={i} className="q-grow">
            <span className="q-grow__main">
              <span className="q-grow__title">{s.label}</span>
              {s.detail && <span className="q-grow__sub">{s.detail}</span>}
            </span>
            {s.url && (
              <a className="btn btn--secondary btn--sm" href={s.url} target="_blank" rel="noreferrer">
                Open
              </a>
            )}
            {s.copy && (
              <Button size="sm" icon={<Copy size={14} />} onClick={() => copyText(s.copy!, "Policy snippet")}>
                Copy
              </Button>
            )}
          </div>
        ))}
      </div>
      {fix?.note && <p className="q-caption">{fix.note}</p>}
    </Dialog>
  );
}

// MARK: Add a person

/** The user name a typed name makes: "Ana Lee" → "ana-lee". */
export function personName(typed: string): string {
  return typed
    .normalize("NFKD")
    .replace(/[̀-ͯ]/g, "")
    .toLowerCase()
    .replace(/[^a-z0-9_-]+/g, "-")
    .replace(/^[^a-z]+/, "")
    .slice(0, 32)
    .replace(/-+$/, "");
}

/** Add person: a name, then one progress line, then the Connect card. */
export function AddPersonFlow({ onClose }: { onClose: () => void }) {
  const [typed, setTyped] = useState("");
  const [id, setId] = useState<string>();
  const [connect, setConnect] = useState<Connect>();
  const [details, setDetails] = useState(false);
  const job = useJob(id);
  const display = typed.trim();
  const name = personName(display);
  const overview = useApp((s) => s.overview);
  const busy = useApp((s) => s.sharingBusy.has("add") || s.sharingBusy.has(`connect:${name}`));
  const taken = !!name && ((overview?.people ?? []).some((p) => p.name === name || p.display.toLowerCase() === display.toLowerCase()) || name === overview?.me.name);
  const ok = validPersonName(name) && validDisplayName(display) && !taken;
  const start = async () => {
    const outcome = await store.sharing("people", "add", { name, display_name: display }, "add", undefined, 60);
    setId(jobId(outcome));
  };
  const newCode = async () => {
    const c = await store.connectPerson(name);
    if (c) setConnect(c);
  };
  useEffect(() => {
    if (job?.state !== "done" || connect) return;
    // Done carries the first card once their Vendetta linked; else a new code is a tap away.
    if (job.pairing) setConnect({ url: job.pairing.web_url, code: job.pairing.code, qr: job.pairing.qr || job.pairing.web_url, expiresMs: job.pairing.expires_ms, invite: `Open ${job.pairing.web_url} and enter ${job.pairing.code}.` });
    else void newCode();
  }, [job?.state]);
  const ready = job?.state === "done";
  const at = job?.step ? job.steps.indexOf(job.step) + 1 : 0;
  return (
    <Dialog
      title={ready ? `${display} is ready` : job ? `Setting up ${display}` : "Add a person"}
      onClose={onClose}
      className="add-person"
      footer={
        ready ? (
          <Button
            variant="primary"
            onClick={() => {
              onClose();
              go({ person: name });
            }}
          >
            Done
          </Button>
        ) : job ? (
          <Button onClick={onClose}>{job.state === "running" ? "Close, it keeps going" : "Close"}</Button>
        ) : (
          <>
            <Button onClick={onClose}>Cancel</Button>
            <Button variant="primary" busy={busy} disabled={!ok} onClick={() => void start()}>
              Add
            </Button>
          </>
        )
      }
    >
      {!job && (
        <label className="field">
          <span className="field__label">Name</span>
          <input value={typed} onChange={(e) => setTyped(e.target.value)} onKeyDown={(e) => e.key === "Enter" && ok && void start()} placeholder="Ana" aria-label="Name" autoFocus={finePointer()} spellCheck={false} autoComplete="off" />
          <span className={cx("field__help", display && !ok && "is-error")} aria-live="polite">
            {taken ? "Someone is already called that." : display && !ok ? "Start with a letter; up to 40 characters, no quotes." : "They get Claude, Git, Voice, and their own Master. You can change it after."}
          </span>
        </label>
      )}
      {job && !ready && (
        <div className="add-progress" aria-label={`${job.step_label ?? "Starting"}: ${job.state}`}>
          <div className="add-progress__bar" aria-hidden>
            <span style={{ width: `${job.state === "failed" ? 100 : Math.max(6, (at / Math.max(1, job.steps.length)) * 100)}%` }} className={cx(job.state === "failed" && "is-failed")} />
          </div>
          <p className={cx("q-caption", job.state === "failed" && "tone-alarm-text")}>{job.state === "failed" ? `Stopped at: ${job.step_label ?? "the start"}` : job.step_label ?? "Starting"}</p>
          {job.state === "failed" && (
            <div className="add-progress__actions">
              <Button size="sm" variant="primary" busy={busy} onClick={() => void start()}>
                Retry
              </Button>
              <Button size="sm" variant="ghost" onClick={() => setDetails(!details)}>
                {details ? "Hide details" : "Details"}
              </Button>
            </div>
          )}
          {details && <JobProgress job={job} />}
        </div>
      )}
      {ready && <ConnectCard display={display} connect={connect} busy={busy} onNewCode={() => void newCode()} />}
    </Dialog>
  );
}

// MARK: Share a project

/**
 * Shares one of my projects with someone. From a project, pick the person;
 * from a person, pick the project. A project on this computer, not in a
 * container, moves into one first.
 */
export function ShareProjectDialog({ overview, project, person, onClose }: { overview: Overview; project?: string; person?: string; onClose: () => void }) {
  const busy = useApp((s) => s.sharingBusy);
  const [moving, setMoving] = useState<{ name: string; folder?: string }>();
  const name = (n: string) => overview.people.find((p) => p.name === n)?.display ?? n;
  const share = async (proj: string, to: string) => {
    const outcome = await store.changeShare("share", { project: proj, person: to }, `Shared ${proj} with ${name(to)}`);
    if (outcome.kind === "done") onClose();
  };
  if (moving) return <ContainerDialog existing={moving.name} folder={moving.folder} onClose={onClose} />;
  const people = overview.people.filter((p) => p.status !== "setting_up" && p.status !== "removing");
  if (project) {
    const mine = overview.me.projects.find((p) => p.name === project);
    if (mine && !mine.container) {
      return (
        <Dialog title={`Share ${project}`} onClose={onClose} className="share-pick">
          <p className="q-caption">Only a project in a container can be shared. Moving {project} into one keeps its folder and its chats.</p>
          <div className="q-group">
            <button type="button" className="q-grow" onClick={() => setMoving({ name: project, folder: mine.folder })}>
              <span className="q-grow__icon">
                <Container size={16} aria-hidden />
              </span>
              <span className="q-grow__main">
                <span className="q-grow__title">Move into a container</span>
              </span>
              <ChevronRight size={15} className="q-grow__chev" aria-hidden />
            </button>
          </div>
        </Dialog>
      );
    }
    const choices = people.filter((p) => !mine?.sharedWith.some((s) => s.person === p.name));
    return (
      <Dialog
        title={`Share ${project}`}
        onClose={onClose}
        className="share-pick"
        footer={
          store.route.kind === "people" ? undefined : (
            <Button
              variant="ghost"
              onClick={() => {
                onClose();
                go({ project });
              }}
            >
              Sharing for {project}
            </Button>
          )
        }
      >
        <p className="q-caption">They can open {project}, start agents in it, and answer them. Their work in it uses {project}’s own Sharing list.</p>
        <div className="q-group">
          {choices.length === 0 && <p className="q-group__empty">{people.length ? "Everyone here has it already." : "Nobody else is on this computer yet."}</p>}
          {choices.map((p) => (
            <button key={p.name} type="button" className="q-grow" disabled={busy.has(`share:share:${project}`)} onClick={() => void share(project, p.name)}>
              <PersonMark person={p} />
              <span className="q-grow__main">
                <span className="q-grow__title">{p.display}</span>
                {p.status !== "online" && <span className="q-grow__sub">Offline: it shows for them once they’re back</span>}
              </span>
              <Plus size={15} className="q-grow__chev" aria-hidden />
            </button>
          ))}
        </div>
      </Dialog>
    );
  }
  const to = person!;
  const containers = overview.me.projects.filter((p) => p.container && !p.sharedWith.some((s) => s.person === to));
  const host = overview.me.projects.filter((p) => !p.container);
  return (
    <Dialog title={`Share a project with ${name(to)}`} onClose={onClose} className="share-pick">
      <p className="q-caption">{name(to)} can open it, start agents in it, and answer them. Their work in it uses the project’s own Sharing list.</p>
      <div className="q-group">
        {containers.map((p) => (
          <button key={p.name} type="button" className="q-grow" disabled={busy.has(`share:share:${p.name}`)} onClick={() => void share(p.name, to)}>
            <span className="q-grow__icon">
              <FolderGit2 size={16} aria-hidden />
            </span>
            <span className="q-grow__main">
              <span className="q-grow__title">{p.name}</span>
              <span className="q-grow__sub">{p.sharedWith.length ? `Shared with ${p.sharedWith.map((s) => s.display).join(", ")}` : "Only you"}</span>
            </span>
            <Plus size={15} className="q-grow__chev" aria-hidden />
          </button>
        ))}
        {host.map((p) => (
          <button key={p.name} type="button" className="q-grow" onClick={() => setMoving({ name: p.name, folder: p.folder })}>
            <span className="q-grow__icon">
              <FolderGit2 size={16} aria-hidden />
            </span>
            <span className="q-grow__main">
              <span className="q-grow__title">{p.name}</span>
              <span className="q-grow__sub">On this computer · Move into a container first</span>
            </span>
            <ChevronRight size={15} className="q-grow__chev" aria-hidden />
          </button>
        ))}
        {containers.length === 0 && host.length === 0 && <p className="q-group__empty">Every project of yours is shared with {name(to)}.</p>}
      </div>
    </Dialog>
  );
}

/** Share one of my projects from where it shows (its screen, a chat's menu): pick the person; its Sharing list is a tap away. */
export function ShareProject({ project, onClose }: { project: string; onClose: () => void }) {
  const overview = useApp((s) => s.overview);
  useEffect(() => {
    void store.refreshOverview();
  }, []);
  if (!overview) return null;
  return <ShareProjectDialog overview={overview} project={project} onClose={onClose} />;
}

// MARK: Rename and remove

export function RenameDialog({ name, display, onClose }: { name: string; display: string; onClose: () => void }) {
  const [value, setValue] = useState(display);
  const busy = useApp((s) => s.sharingBusy.has(`rename:${name}`));
  const ok = validDisplayName(value.trim());
  const save = async () => {
    const outcome = await store.sharing("people", "rename", { name, display_name: value.trim() }, `rename:${name}`, `${display} is now ${value.trim()}`);
    if (outcome.kind === "done") {
      void store.refreshOverview();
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
        <span className="field__label">Name</span>
        <input value={value} onChange={(e) => setValue(e.target.value)} onKeyDown={(e) => e.key === "Enter" && ok && void save()} autoFocus spellCheck={false} autoComplete="off" />
        {!ok && <span className="field__help is-error">1–40 characters, no quotes.</span>}
      </label>
    </Dialog>
  );
}

export function RemoveDialog({ name, display, plan, onClose }: { name: string; display: string; plan: RemovalPlan; onClose: () => void }) {
  const [typed, setTyped] = useState("");
  const [id, setId] = useState<string>();
  const job = useJob(id);
  const busy = useApp((s) => s.sharingBusy.has(`remove:${name}`));
  const left = useRef(false);
  const remove = async () => {
    const outcome = await store.sharing("people", "remove", { plan: plan.plan }, `remove:${name}`, undefined, 60);
    setId(jobId(outcome));
  };
  useEffect(() => {
    if (job?.state === "done" && !left.current) {
      left.current = true;
      void store.refreshOverview();
      go(undefined);
    }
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
            <Button variant="danger" busy={busy} disabled={typed !== display && typed !== name} onClick={() => void remove()}>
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
            <span className="field__label">Type {display} to remove them</span>
            <input value={typed} onChange={(e) => setTyped(e.target.value)} autoFocus spellCheck={false} autoComplete="off" aria-label={`Type ${display} to confirm`} />
          </label>
        </>
      )}
    </Dialog>
  );
}
