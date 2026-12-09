// People: the list with You and Everyone on top, one screen per person, and
// one per project for whom it is shared with and what it gets
// (docs/dev/plans/sharing.md). Desktop shows the list beside the open screen;
// a phone, one at a time.
import { ChevronRight, Container, Copy, Download, FolderGit2, KeyRound, Plus, QrCode as QrIcon, UserRound, UsersRound } from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import { type Item, type Overview, type Person, type PickerKind, basicItem, loginChoice, ofKind, personTarget, plural, projectTarget, shownAddress } from "../kit/people";
import { type Job, type RemovalPlan, jobSteps, peopleJobs } from "../kit/sharing";
import { store, useApp } from "../model/store";
import { Button, type Confirmation, ConfirmDialog, Dialog, Empty, SectionLabel, SkeletonRows, Spinner, Switch, cx } from "./common";
import { leaveConfirmation, unshareConfirmation } from "./Sharing";
import { runContribution, useSlot } from "./plugin/slots";
import { BASIC, type Basic, BasicRow, KindIcon, PICKER, PickerDialog, PickerRow, SharingList, itemNote } from "./PeopleSharing";
import { AddPersonFlow, ConnectDialog, FixDialog, RemoveDialog, RenameDialog, ShareProjectDialog, copyText } from "./PeopleSheets";

export { ShareProject } from "./PeopleSheets";

/** What the People route opens: the list alone, a person (or `everyone`, `me`), or a project. */
export type PeopleView = { person?: string } | { project: string; owner?: string };

const EVERYONE = "everyone";
const ME = "me";

export const go = (view: PeopleView | undefined) => store.show(view && "project" in view ? { kind: "people", project: view.project, owner: view.owner } : { kind: "people", person: view?.person });

function useOverview(): { overview?: Overview; error?: string } {
  const overview = useApp((s) => s.overview);
  const error = useApp((s) => s.overviewError);
  const online = useApp((s) => s.link.kind === "online");
  useEffect(() => {
    if (online) void store.refreshOverview();
  }, [online]);
  return { overview, error };
}

export function useNarrow(): boolean {
  const [narrow, setNarrow] = useState(() => window.innerWidth < 900);
  useEffect(() => {
    const resize = () => setNarrow(window.innerWidth < 900);
    window.addEventListener("resize", resize);
    return () => window.removeEventListener("resize", resize);
  }, []);
  return narrow;
}

export function PeopleScreen({ view }: { view: PeopleView }) {
  const { overview, error } = useOverview();
  const narrow = useNarrow();
  const [adding, setAdding] = useState(false);
  const open = "project" in view || !!view.person;
  const admin = !!overview?.me.admin;
  return (
    <main className={cx("screen screen--people", narrow && open && "is-detail")} aria-label="Sharing">
      {narrow && open ? (
        <header className="screen__head">
          <h1>{"project" in view ? view.project : view.person === ME ? "You" : view.person === EVERYONE ? "Everyone" : (overview?.people.find((p) => p.name === view.person)?.display_name ?? overview?.admin?.display_name ?? view.person)}</h1>
        </header>
      ) : (
        <header className="screen__head">
          <h1>Sharing</h1>
          <span className="screen__spacer" />
          {admin && (
            <Button size="sm" variant="primary" icon={<Plus size={14} />} onClick={() => setAdding(true)}>
              Add person
            </Button>
          )}
        </header>
      )}
      <div className={cx("screen__body", !narrow && "screen__body--split people-split")}>
        {(!narrow || !open) && (
          <div className="people-split__list">
            <PeopleList overview={overview} error={error} view={view} onAdd={() => setAdding(true)} />
          </div>
        )}
        {(!narrow || open) && (
          <div className="people-split__detail">
            {open ? (
              overview ? (
                <Detail overview={overview} view={view} />
              ) : error ? (
                <Empty title="Couldn’t read People">{error}</Empty>
              ) : (
                <SkeletonRows count={4} label="Loading" />
              )
            ) : (
              !narrow &&
              overview && (
                <Empty icon={<UsersRound size={22} />} title="Choose someone">
                  What you share with them, and their projects, show here.
                </Empty>
              )
            )}
          </div>
        )}
      </div>
      {adding && <AddPersonFlow onClose={() => setAdding(false)} />}
    </main>
  );
}

// MARK: List

function PeopleList({ overview, error, view, onAdd }: { overview?: Overview; error?: string; view: PeopleView; onAdd: () => void }) {
  const allJobs = useApp((s) => s.state.jobs);
  // The worker's Secrets page: every credential, Proton Pass, and what agents may use.
  const secrets = useSlot("settings").find((c) => c.plugin === "vendetta" && c.id === "secrets");
  if (!overview) return error ? <Empty title="Couldn’t list people">{error}</Empty> : <SkeletonRows count={4} label="Loading people" />;
  // An add shows as its person's row once listed; until then, its own.
  const jobs = peopleJobs(allJobs).filter((j) => !overview.people.some((p) => p.name === j.target));
  const selected = "project" in view ? (view.owner ?? ME) : view.person;
  return (
    <nav className="people-list" aria-label="People">
      <ListRow mark={<span className="people-mark"><UserRound size={16} aria-hidden /></span>} title="You" sub={overview.me.line} current={selected === ME} onClick={() => go({ person: ME })} />
      {overview.everyone && (
        <ListRow
          mark={<span className="people-mark"><UsersRound size={16} aria-hidden /></span>}
          title="Everyone"
          sub={overview.everyone.line || "Nothing shared with everyone"}
          current={selected === EVERYONE}
          onClick={() => go({ person: EVERYONE })}
        />
      )}
      {overview.admin && (
        <ListRow
          mark={<span className="people-mark is-person">{overview.admin.display_name.slice(0, 1).toUpperCase()}</span>}
          title={overview.admin.display_name}
          sub={`What ${overview.admin.display_name} gives you`}
          current={selected === overview.admin.name}
          onClick={() => go({ person: overview.admin!.name })}
        />
      )}
      {jobs.map((job) => (
        <JobRow key={job.id} job={job} />
      ))}
      {overview.people.map((p) => (
        <ListRow key={p.name} mark={<PersonMark person={p} />} title={p.display_name} sub={<PersonLine person={p} />} current={selected === p.name} onClick={() => go({ person: p.name })} />
      ))}
      {overview.me.admin && overview.people.length === 0 && !jobs.length && (
        <div className="people-list__empty">
          <p className="small muted">Each person gets their own Vendetta on this host, with their own chats. Their agents run in sandboxes.</p>
          <Button size="sm" icon={<Plus size={14} />} onClick={onAdd}>
            Add person
          </Button>
        </div>
      )}
      {overview.me.admin && overview.host?.sharing.some((i) => i.kind === "claude") && (
        // The admin's own agents: their Claude's source, while there is a choice.
        <section className="people-host" aria-label="Your agents here">
          <SectionLabel title="Your agents here" />
          <p className="q-caption">Agents this worker starts on its own host.</p>
          <div className="q-group">
            <BasicRow kind="claude" target="host" items={overview.host.sharing} />
          </div>
        </section>
      )}
      {overview.me.admin && secrets && (
        <>
          <SectionLabel title="Passwords" />
          <ListRow
            mark={<span className="people-mark"><KeyRound size={16} aria-hidden /></span>}
            title={secrets.label}
            sub={secrets.badge ? "Config changes wait for you" : "Every credential, Proton Pass, and what agents may use"}
            onClick={() => runContribution(secrets)}
          />
        </>
      )}
    </nav>
  );
}

function ListRow({ mark, title, sub, current, onClick }: { mark: React.ReactNode; title: string; sub: React.ReactNode; current?: boolean; onClick: () => void }) {
  return (
    <button type="button" className={cx("people-row", current && "is-current")} aria-current={current ? "page" : undefined} onClick={onClick}>
      {mark}
      <span className="people-row__main">
        <span className="people-row__title">{title}</span>
        <span className="people-row__sub">{sub}</span>
      </span>
      <ChevronRight size={15} className="people-row__chev" aria-hidden />
    </button>
  );
}

function JobRow({ job }: { job: Job }) {
  return (
    <div className={cx("people-row is-job", job.state === "failed" && "is-failed")} aria-label={job.title || job.target}>
      <span className="people-mark">{job.state === "running" ? <Spinner size={14} label="Working" /> : <UserRound size={16} aria-hidden />}</span>
      <span className="people-row__main">
        <span className="people-row__title">{job.target}</span>
        <span className={cx("people-row__sub", job.state === "failed" && "tone-alarm-text")}>{job.state === "failed" ? "Didn’t finish" : job.step_label || "Starting"}</span>
      </span>
    </div>
  );
}

type Tone = "live" | "ask" | "off" | "busy";
function toneOf(p: Person): Tone {
  if (p.status === "setting_up" || p.status === "removing") return "busy";
  if (p.status !== "online") return "off";
  return p.address.state === "fix" ? "ask" : "live";
}

function statusWords(p: Person): string {
  if (p.status === "removing") return "Being removed";
  if (p.status === "setting_up") return p.setup?.state === "failed" ? "Setup didn’t finish" : "Setting up";
  const tone = toneOf(p);
  return tone === "live" ? "Online" : tone === "ask" ? "Address not live yet" : "Offline";
}

export function PersonMark({ person, large }: { person: Person; large?: boolean }) {
  return (
    <span className={cx("people-mark is-person", large && "is-large")} aria-hidden>
      {person.display_name.slice(0, 1).toUpperCase()}
      <i className={cx("people-dot", `is-${toneOf(person)}`)} />
    </span>
  );
}

function PersonLine({ person }: { person: Person }) {
  const tone = toneOf(person);
  if (tone === "ask") return <span className="tone-ask-text">Address not live yet</span>;
  if (tone === "busy") return <span className={cx(person.setup?.state === "failed" && "tone-alarm-text")}>{statusWords(person)}</span>;
  if (tone === "off") return <span>Offline{person.line ? ` · ${person.line}` : ""}</span>;
  return <>{person.line}</>;
}

// MARK: Detail

function Detail({ overview, view }: { overview: Overview; view: PeopleView }) {
  if ("project" in view) {
    if (!view.owner) return <MyProjectScreen key={view.project} overview={overview} project={view.project} />;
    const owner = overview.people.find((p) => p.name === view.owner);
    if (!owner) return <Empty title="Not found">Nobody here is called {view.owner}.</Empty>;
    return <TheirProjectScreen key={`${view.owner}/${view.project}`} overview={overview} owner={owner} project={view.project} />;
  }
  if (view.person === ME) return <YouScreen overview={overview} />;
  if (view.person === EVERYONE && overview.everyone) return <EveryoneScreen overview={overview} />;
  if (overview.admin && view.person === overview.admin.name) return <AdminScreen overview={overview} />;
  const person = overview.people.find((p) => p.name === view.person);
  if (!person) return <Gone name={view.person ?? ""} />;
  return <PersonScreen key={person.name} overview={overview} person={person} />;
}

/** Someone no longer here (removed, here or elsewhere): back to the list. */
function Gone({ name }: { name: string }) {
  useEffect(() => {
    const t = setTimeout(() => go(undefined), 1500);
    return () => clearTimeout(t);
  }, []);
  return <Empty title="Not found">Nobody here is called {name}.</Empty>;
}

function Head({ mark, title, status }: { mark: React.ReactNode; title: string; status: React.ReactNode }) {
  return (
    <header className="person-head">
      {mark}
      <div className="person-head__text">
        <h2>{title}</h2>
        <span className="person-head__status">{status}</span>
      </div>
    </header>
  );
}

function PersonScreen({ overview, person }: { overview: Overview; person: Person }) {
  const [connect, setConnect] = useState(false);
  const [fix, setFix] = useState(false);
  const [share, setShare] = useState(false);
  const [rename, setRename] = useState(false);
  const [removing, setRemoving] = useState<RemovalPlan>();
  const [confirm, setConfirm] = useState<Confirmation>();
  const busy = useApp((s) => s.sharingBusy);
  const masterJob = useApp((s) => !!s.state.jobs?.some((j) => j.kind === "people_update" && j.target === person.name && j.state === "running"));
  const setupJob = useApp((s) => (person.setup ? (s.state.jobs?.find((j) => j.id === person.setup!.job) ?? overview.jobs.find((j) => j.id === person.setup!.job)) : undefined));
  const admin = overview.me.admin;
  const tone = toneOf(person);
  const settingUp = person.status === "setting_up";
  const update = () => void store.sharing("people", "update", { name: person.name }, `update:${person.name}`, undefined, 60);
  const setMaster = (on: boolean) => {
    const run = () => void store.sharing("people", "master", { name: person.name, on }, `master:${person.name}`, undefined, 60);
    if (on) return run();
    setConfirm({ title: `Turn off ${person.display_name}’s own Master?`, message: person.master_off_confirm, confirm: "Turn off", danger: true, onConfirm: run });
  };
  const remove = async () => {
    const plan = await store.removalPlan("people", { name: person.name }, `remove:${person.name}`);
    if (plan) setRemoving(plan);
  };
  const at = setupJob?.step ? setupJob.steps.indexOf(setupJob.step) + 1 : 0;
  return (
    <article className="person-screen" aria-label={person.display_name}>
      <header className="person-head">
        <PersonMark person={person} large />
        <div className="person-head__text">
          <h2>{person.display_name}</h2>
          <span className="person-head__status">
            <i className={cx("people-dot is-inline", `is-${tone}`)} aria-hidden />
            {statusWords(person)}
            {person.account && <span className="muted"> · {person.account}</span>}
          </span>
        </div>
        {admin && person.outdated && (
          <Button size="sm" icon={<Download size={14} />} busy={busy.has(`update:${person.name}`)} onClick={update}>
            Update
          </Button>
        )}
      </header>
      {settingUp && (
        <div className="person-setup">
          <div className="add-progress__bar" aria-hidden>
            <span style={{ width: `${Math.max(6, (at / Math.max(1, setupJob?.steps.length ?? 1)) * 100)}%` }} className={cx(person.setup?.state === "failed" && "is-failed")} />
          </div>
          <p className={cx("q-caption", person.setup?.state === "failed" && "tone-alarm-text")}>{person.setup?.error ?? (setupJob && jobSteps(setupJob).find((s) => s.state === "running" || s.state === "failed")?.label) ?? "Starting"}</p>
        </div>
      )}
      {admin && !settingUp && person.address.url && (
        <div className="person-address">
          <span className="mono person-address__url" title={person.address.url}>
            {shownAddress(person.address.url)}
          </span>
          <Button size="sm" variant="ghost" icon={<Copy size={14} />} onClick={() => copyText(person.address.url, "Address")}>
            Copy
          </Button>
          <Button size="sm" variant="primary" icon={<QrIcon size={14} />} disabled={person.status !== "online"} title={person.status !== "online" ? `${person.display_name}’s Vendetta is offline` : undefined} onClick={() => setConnect(true)}>
            Connect a device
          </Button>
        </div>
      )}
      {admin && person.address.state === "fix" && (
        <div className="person-fix" role="status">
          <i className="people-dot is-inline is-ask" aria-hidden />
          <span className="person-fix__text">The address isn’t live yet.</span>
          <Button size="sm" onClick={() => setFix(true)}>
            Fix
          </Button>
        </div>
      )}
      <div className={cx("person-cols", !admin && "is-single")}>
        <div className="person-cols__col">
          <div className="person-projects">
          <SectionLabel title="Projects" />
          <div className="q-group">
            {person.projects.length === 0 && (!admin || settingUp) && <p className="q-group__empty">No projects yet.</p>}
            {person.projects.map((p) => (
              <ProjectRow key={`${p.owner === "me"}/${p.name}`} person={person} project={p} admin={admin} />
            ))}
            {admin && !settingUp && (
              <button type="button" className="q-grow is-add" onClick={() => setShare(true)}>
                <Plus size={15} aria-hidden /> Share a project with {person.display_name}
              </button>
            )}
          </div>
          </div>
          {admin && (
            <div className="person-settings">
              <SectionLabel title={person.display_name} />
              <div className="q-group">
                <div className="q-grow">
                  <span className="q-grow__main">
                    <span className="q-grow__title">Their own Master</span>
                    <span className="q-grow__sub">An agent of theirs for their own work</span>
                  </span>
                  <Switch checked={!!person.master} label="Their own Master" disabled={busy.has(`master:${person.name}`) || masterJob || settingUp} onChange={setMaster} />
                </div>
                <button type="button" className="q-grow" onClick={() => setRename(true)}>
                  <span className="q-grow__main">
                    <span className="q-grow__title">Rename</span>
                  </span>
                  <ChevronRight size={15} className="q-grow__chev" aria-hidden />
                </button>
                <button type="button" className="q-grow is-danger" disabled={busy.has(`remove:${person.name}`) || person.status === "removing"} onClick={() => void remove()}>
                  Remove {person.display_name}
                </button>
              </div>
            </div>
          )}
        </div>
        {admin && (
          <div className="person-cols__col person-sharing">
            <SharingList target={personTarget(person.name)} items={person.sharing} who={person.display_name} caption={`For every project ${person.display_name} makes, and ${person.display_name}’s Master.`} basics={["claude", "codex", "agy", "git", "voice"]} editable />
          </div>
        )}
      </div>
      {connect && <ConnectDialog person={person} onClose={() => setConnect(false)} />}
      {fix && <FixDialog person={person} onClose={() => setFix(false)} />}
      {share && <ShareProjectDialog overview={overview} person={person.name} onClose={() => setShare(false)} />}
      {rename && <RenameDialog name={person.name} display={person.display_name} onClose={() => setRename(false)} />}
      {removing && <RemoveDialog name={person.name} display={person.display_name} plan={removing} onClose={() => setRemoving(undefined)} />}
      {confirm && <ConfirmDialog confirmation={confirm} onClose={() => setConfirm(undefined)} />}
    </article>
  );
}

function ProjectRow({ person, project, admin }: { person: Person; project: Person["projects"][number]; admin: boolean }) {
  const sub = project.owner === "me" ? `Yours · ${person.display_name} can open it` : project.shared_with_me ? `${person.display_name}’s · shared with you` : `${person.display_name}’s`;
  const open = admin || project.owner === "me";
  const Tag = open ? "button" : "div";
  return (
    <Tag type={open ? "button" : undefined} className="q-grow" onClick={open ? () => go(project.owner === "me" ? { project: project.name } : { project: project.name, owner: person.name }) : undefined}>
      <span className="q-grow__icon">
        <FolderGit2 size={16} aria-hidden />
      </span>
      <span className="q-grow__main">
        <span className="q-grow__title">{project.name}</span>
        <span className="q-grow__sub">{sub}</span>
      </span>
      {(project.owner === "me" || project.shared_with_me) && <span className="q-chip">{project.owner === "me" ? "Shared" : "With you"}</span>}
      {open && <ChevronRight size={15} className="q-grow__chev" aria-hidden />}
    </Tag>
  );
}

function YouScreen({ overview }: { overview: Overview }) {
  const [share, setShare] = useState<string>();
  const received = overview.people.flatMap((p) => p.projects.filter((q) => q.owner !== "me" && q.shared_with_me).map((q) => ({ ...q, owner: p })));
  return (
    <article className="person-screen" aria-label="You">
      <Head mark={<span className="people-mark is-large"><UserRound size={22} aria-hidden /></span>} title={overview.me.display_name} status={<span className="muted">{overview.me.line}</span>} />
      <div className="person-cols is-single">
        <div className="person-cols__col">
          <SectionLabel title="Your projects" />
          <div className="q-group">
            {overview.me.projects.length === 0 && <p className="q-group__empty">No projects yet.</p>}
            {overview.me.projects.map((p) =>
              p.sandbox ? (
                <button key={p.name} type="button" className="q-grow" onClick={() => go({ project: p.name })}>
                  <span className="q-grow__icon">
                    <FolderGit2 size={16} aria-hidden />
                  </span>
                  <span className="q-grow__main">
                    <span className="q-grow__title">{p.name}</span>
                    <span className="q-grow__sub">{p.shared_with.length ? `Shared with ${p.shared_with.map((s) => s.display_name).join(", ")}` : "Only you"}</span>
                  </span>
                  <ChevronRight size={15} className="q-grow__chev" aria-hidden />
                </button>
              ) : (
                <button key={p.name} type="button" className="q-grow" disabled={!overview.me.admin} onClick={() => setShare(p.name)}>
                  <span className="q-grow__icon">
                    <FolderGit2 size={16} aria-hidden />
                  </span>
                  <span className="q-grow__main">
                    <span className="q-grow__title">{p.name}</span>
                    <span className="q-grow__sub">On this host · Move it into a sandbox to share it</span>
                  </span>
                  <ChevronRight size={15} className="q-grow__chev" aria-hidden />
                </button>
              ),
            )}
          </div>
          {received.length > 0 && (
            <>
              <SectionLabel title="Shared with you" />
              <div className="q-group">
                {received.map((p) => (
                  <button key={`${p.owner.name}/${p.name}`} type="button" className="q-grow" onClick={() => go(overview.me.admin ? { project: p.name, owner: p.owner.name } : { person: p.owner.name })}>
                    <span className="q-grow__icon">
                      <FolderGit2 size={16} aria-hidden />
                    </span>
                    <span className="q-grow__main">
                      <span className="q-grow__title">{p.name}</span>
                      <span className="q-grow__sub">{p.owner.display_name}’s</span>
                    </span>
                    <ChevronRight size={15} className="q-grow__chev" aria-hidden />
                  </button>
                ))}
              </div>
            </>
          )}
        </div>
      </div>
      {share && <ShareProjectDialog overview={overview} project={share} onClose={() => setShare(undefined)} />}
    </article>
  );
}

function EveryoneScreen({ overview }: { overview: Overview }) {
  const n = overview.people.length;
  return (
    <article className="person-screen" aria-label="Everyone">
      <Head mark={<span className="people-mark is-large"><UsersRound size={22} aria-hidden /></span>} title="Everyone" status={<span className="muted">{n ? `${plural(n, "person", "people")} now, and anyone you add later` : "Anyone you add"}</span>} />
      <div className="person-cols is-single">
        <div className="person-cols__col">
          <SharingList target="everyone" items={overview.everyone?.sharing ?? []} who="everyone" caption="For every person and every sandbox project, yours too." basics={["claude", "codex", "agy", "git", "voice"]} editable={overview.me.admin} />
        </div>
      </div>
    </article>
  );
}

/** On a person's own Vendetta: what the admin gives them, read-only. */
function AdminScreen({ overview }: { overview: Overview }) {
  const admin = overview.admin!;
  return (
    <article className="person-screen" aria-label={admin.display_name}>
      <Head mark={<span className="people-mark is-person is-large">{admin.display_name.slice(0, 1).toUpperCase()}</span>} title={admin.display_name} status={<span className="muted">What {admin.display_name} gives you</span>} />
      <div className="person-cols is-single">
        <div className="person-cols__col">
          <SectionLabel title="For all your projects" />
          <Chips items={admin.sharing} />
          {Object.entries(admin.project_sharing).map(([project, items]) => (
            <div key={project}>
              <SectionLabel title={project} />
              <Chips items={items} />
            </div>
          ))}
        </div>
      </div>
    </article>
  );
}

function Chips({ items, owner }: { items: Item[]; owner?: string }) {
  if (!items.length) return <p className="q-caption">Nothing yet</p>;
  return (
    <div className="people-chips">
      {items.map((i) => (
        <span key={i.what} className={cx("q-chip", !i.here && "is-dim")} title={itemNote(i, owner)}>
          <KindIcon kind={i.kind} /> {i.title}
        </span>
      ))}
    </div>
  );
}

function MyProjectScreen({ overview, project }: { overview: Overview; project: string }) {
  const [share, setShare] = useState(false);
  const [confirm, setConfirm] = useState<Confirmation>();
  const mine = overview.me.projects.find((p) => p.name === project);
  const items = overview.projects[project];
  if (!mine) return <Empty title="Not found">You have no project called {project}.</Empty>;
  const admin = overview.me.admin;
  return (
    <article className="person-screen" aria-label={`${project} sharing`}>
      <Head
        mark={<span className="people-mark is-large"><FolderGit2 size={20} aria-hidden /></span>}
        title={project}
        status={
          <span className="muted">
            Yours ·{" "}
            {mine.sandbox ? (
              <>
                <Container size={12} aria-hidden /> sandbox
              </>
            ) : (
              "on this host"
            )}
          </span>
        }
      />
      <div className="person-cols is-single">
        <div className="person-cols__col">
          <SectionLabel title="Shared with" />
          <div className="q-group">
            {mine.shared_with.map((s) => {
              const person = overview.people.find((p) => p.name === s.person);
              return (
                <div key={s.person} className="q-grow">
                  {person ? <PersonMark person={person} /> : <UserRound size={16} aria-hidden />}
                  <span className="q-grow__main">
                    <button type="button" className="q-grow__title is-link" onClick={() => go({ person: s.person })}>
                      {s.display_name}
                    </button>
                  </span>
                  <Button size="sm" variant="ghost" onClick={() => setConfirm(unshareConfirmation({ id: s.share, project, person: s.person, name: s.display_name, created_ms: 0 }))}>
                    Stop sharing
                  </Button>
                </div>
              );
            })}
            {admin && (
              <button type="button" className="q-grow is-add" onClick={() => setShare(true)}>
                <Plus size={15} aria-hidden /> {mine.sandbox ? "Share with someone" : "Move into a sandbox to share it"}
              </button>
            )}
            {!admin && mine.shared_with.length === 0 && <p className="q-group__empty">Only you.</p>}
          </div>
          {mine.sandbox && items && (
            <SharingList target={projectTarget(project)} items={items} who={project} caption={`For agents in ${project}, whoever starts them. Claude and Git are your own login.`} basics={["codex", "agy"]} editable={admin} />
          )}
        </div>
      </div>
      {share && <ShareProjectDialog overview={overview} project={project} onClose={() => setShare(false)} />}
      {confirm && <ConfirmDialog confirmation={confirm} onClose={() => setConfirm(undefined)} />}
    </article>
  );
}

const THEIR_BASICS: Basic[] = ["claude", "codex", "agy", "git"];

function TheirProjectScreen({ overview, owner, project }: { overview: Overview; owner: Person; project: string }) {
  const [confirm, setConfirm] = useState<Confirmation>();
  const [adding, setAdding] = useState(false);
  const [picker, setPicker] = useState<PickerKind>();
  const entry = owner.projects.find((p) => p.owner !== "me" && p.name === project);
  const items = useMemo(() => owner.project_sharing[project] ?? [], [owner, project]);
  const group = useApp((s) => Object.values(s.state.groups).find((g) => g.name === project && g.sharedBy === owner.display_name));
  if (!entry) return <Empty title="Not found">{owner.display_name} has no project called {project}.</Empty>;
  const admin = overview.me.admin;
  // Claude from them shows as a row while its source can be chosen here.
  const claudeRow = items.some((i) => !i.here && !!loginChoice(i));
  const from = items.filter((i) => !i.here && !(claudeRow && i.kind === "claude"));
  const extra = items.filter((i) => i.here);
  const target = projectTarget(project, owner.name);
  const basics = THEIR_BASICS.filter((k) => !!basicItem(extra, k) || (k === "claude" && claudeRow));
  const pickers = (["skill", "mcp", "pass"] as const).filter((k) => ofKind(extra, k).length);
  const offer = [...THEIR_BASICS.filter((k) => !basicItem(items, k)), ...(["skill", "mcp", "pass"] as const).filter((k) => !pickers.includes(k))];
  return (
    <article className="person-screen" aria-label={`${project} sharing`}>
      <Head
        mark={<span className="people-mark is-large"><FolderGit2 size={20} aria-hidden /></span>}
        title={project}
        status={
          <span className="muted">
            {owner.display_name}’s{entry.shared_with_me ? " · shared with you" : ""} · <Container size={12} aria-hidden /> sandbox
          </span>
        }
      />
      <div className="person-cols is-single">
        <div className="person-cols__col">
          <SectionLabel title={`From ${owner.display_name}`} />
          <p className="q-caption">Everything {owner.display_name} has applies here.</p>
          <Chips items={from} owner={owner.display_name} />
          {admin && (
            <>
              <SectionLabel title={`Extra for ${project}`} />
              <div className="q-group">
                {basics.map((k) => (
                  <BasicRow key={k} kind={k} target={target} items={items} owner={owner.display_name} />
                ))}
                {pickers.map((k) => (
                  <PickerRow key={k} kind={k} items={extra} onOpen={() => setPicker(k)} />
                ))}
                {offer.length > 0 && (
                  <button type="button" className="q-grow is-add" onClick={() => setAdding(true)}>
                    <Plus size={15} aria-hidden /> Add {offerWords(offer)}
                  </button>
                )}
              </div>
            </>
          )}
          {entry.shared_with_me && entry.share && (
            <>
              <SectionLabel title="" />
              <div className="q-group">
                {group && (
                  <a className="q-grow" href={`#/project/${encodeURIComponent(group.name)}`}>
                    <span className="q-grow__main">
                      <span className="q-grow__title">Open {project}</span>
                    </span>
                    <ChevronRight size={15} className="q-grow__chev" aria-hidden />
                  </a>
                )}
                <button type="button" className="q-grow is-danger" onClick={() => setConfirm(leaveConfirmation({ id: entry.share!, project, by: owner.display_name }, (id) => store.changeShare("leave", { id }, `Left ${owner.display_name}’s ${project}`).then(() => undefined)))}>
                  Leave {project}
                </button>
              </div>
            </>
          )}
        </div>
      </div>
      {adding && (
        <Dialog title={`Extra for ${project}`} onClose={() => setAdding(false)} className="dialog--confirm">
          <div className="q-group">
            {offer.map((k) => {
              const basic = k in BASIC;
              return (
                <button
                  key={k}
                  type="button"
                  className="q-grow"
                  onClick={() => {
                    setAdding(false);
                    if (basic) void store.sharingSet(target, k, true);
                    else setPicker(k as PickerKind);
                  }}
                >
                  <span className="q-grow__icon">{basic ? BASIC[k as Basic].icon : PICKER[k as PickerKind].icon}</span>
                  <span className="q-grow__main">
                    <span className="q-grow__title">{basic ? BASIC[k as Basic].label : PICKER[k as PickerKind].title}</span>
                    {basic && <span className="q-grow__sub">For agents in {project}, even without {owner.display_name}’s</span>}
                  </span>
                  {basic ? <Plus size={15} className="q-grow__chev" aria-hidden /> : <ChevronRight size={15} className="q-grow__chev" aria-hidden />}
                </button>
              );
            })}
          </div>
        </Dialog>
      )}
      {picker && <PickerDialog kind={picker} target={target} who={project} owner={owner.display_name} onClose={() => setPicker(undefined)} />}
      {confirm && <ConfirmDialog confirmation={confirm} onClose={() => setConfirm(undefined)} />}
    </article>
  );
}

function offerWords(kinds: readonly (Basic | PickerKind)[]): string {
  const words = kinds.map((k) => (k in BASIC ? BASIC[k as Basic].label : PICKER[k as PickerKind].title));
  if (words.length === 1) return words[0];
  if (words.length === 2) return `${words[0]} or ${words[1]}`;
  return `${words.slice(0, -1).join(", ")}, or ${words[words.length - 1]}`;
}
