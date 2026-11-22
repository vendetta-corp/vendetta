// People: the admin's list of people with Everyone on top, one screen per
// person, and one per project for what it is shared with and what it gets.
// Desktop shows the list and the open screen side by side; a phone, one at a time.
import { ArrowLeft, Check, ChevronRight, Container, Copy, Download, FolderGit2, Globe, KeyRound, Mic, Plug, Plus, QrCode as QrIcon, ScrollText, Search, Sparkles, GitBranch, UserRound, UsersRound } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import {
  type Overview,
  type OverviewPerson,
  type PickerKind,
  type ProjectInfo,
  type SharedItem,
  type SourceEntry,
  type Target,
  kindOf,
  ofKind,
  plural,
  summary,
} from "../kit/people";
import { type Job, type Pairing, type RemovalPlan, jobTitle, peopleJobs, validDisplayName, validPersonName } from "../kit/sharing";
import { store, useApp } from "../model/store";
import { Button, type Confirmation, ConfirmDialog, Dialog, Empty, SectionLabel, SkeletonRows, Spinner, Switch, cx } from "./common";
import { ContainerDialog, JobProgress, QrCode, jobId, unshareConfirmation, useJob, leaveConfirmation, useLeave } from "./Sharing";
import { finePointer } from "./viewport";

/** What the People route opens: the list alone, a person, Everyone, me, or a project. */
export type PeopleView = { person?: string } | { project: string; owner?: string };

const EVERYONE = "everyone";
const ME = "me";

function useOverview(): { overview?: Overview; error?: string } {
  const overview = useApp((s) => s.overview);
  const error = useApp((s) => s.overviewError);
  const online = useApp((s) => s.link.kind === "online");
  // People, shares, and finished jobs change what it says: read it again on each.
  const people = useApp((s) => s.state.people);
  const shares = useApp((s) => s.state.shares);
  const ended = useApp((s) => (s.state.jobs ?? []).filter((j) => j.state !== "running").length);
  useEffect(() => {
    if (online) void store.refreshOverview();
  }, [online, people, shares, ended]);
  return { overview, error };
}

function useNarrow(): boolean {
  const [narrow, setNarrow] = useState(() => window.innerWidth < 900);
  useEffect(() => {
    const resize = () => setNarrow(window.innerWidth < 900);
    window.addEventListener("resize", resize);
    return () => window.removeEventListener("resize", resize);
  }, []);
  return narrow;
}

const go = (view: PeopleView | undefined) => store.show(view && "project" in view ? { kind: "people", project: view.project, owner: view.owner } : { kind: "people", person: view?.person });

export function PeopleScreen({ view }: { view: PeopleView }) {
  const { overview, error } = useOverview();
  const narrow = useNarrow();
  const admin = useApp((s) => s.state.admin);
  const [adding, setAdding] = useState(false);
  const open = "project" in view || !!view.person;
  const detail = overview && <Detail overview={overview} view={view} />;
  const list = (
    <PeopleList overview={overview} error={error} view={view} onAdd={() => setAdding(true)} />
  );
  return (
    <main className={cx("screen screen--people", narrow && open && "is-detail")} aria-label="People">
      {(!narrow || !open) && (
        <header className="screen__head">
          <h1>People</h1>
          <span className="screen__spacer" />
          {admin && (
            <Button size="sm" variant="primary" icon={<Plus size={14} />} onClick={() => setAdding(true)}>
              Add person
            </Button>
          )}
        </header>
      )}
      <div className={cx("screen__body", !narrow && "screen__body--split people-split")}>
        {(!narrow || !open) && <div className="people-split__list">{list}</div>}
        {(!narrow || open) && (
          <div className="people-split__detail">
            {narrow && open && (
              <button type="button" className="people-back" onClick={() => go("project" in view && view.owner ? { person: view.owner } : undefined)}>
                <ArrowLeft size={16} aria-hidden /> {"project" in view && view.owner ? overview?.people.find((p) => p.name === view.owner)?.display ?? "Back" : "People"}
              </button>
            )}
            {open ? detail ?? <SkeletonRows count={4} label="Loading" /> : !narrow && overview && <Empty icon={<UsersRound size={22} />} title="Choose someone">What you share with them, and their projects, show here.</Empty>}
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
  const jobs = useMemo(() => peopleJobs(allJobs), [allJobs]);
  const containers = useApp((s) => s.containers[""]);
  if (!overview) return error ? <Empty title="Couldn’t list people">{error}</Empty> : <SkeletonRows count={4} label="Loading people" />;
  const selected = "project" in view ? (view.owner ?? ME) : view.person;
  const mine = overview.projects.filter((p) => !p.owner);
  const sharedMine = mine.filter((p) => p.sharedWith.length).length;
  const myCount = containers?.filter((c) => c.state !== "absent").length ?? mine.length;
  return (
    <nav className="people-list" aria-label="People">
      <ListRow
        mark={<span className="people-mark"><UserRound size={16} aria-hidden /></span>}
        title="You"
        sub={[plural(myCount, "project"), sharedMine ? `${sharedMine} shared` : ""].filter(Boolean).join(" · ")}
        current={selected === ME}
        onClick={() => go({ person: ME })}
      />
      {overview.admin && (
        <ListRow
          mark={<span className="people-mark"><UsersRound size={16} aria-hidden /></span>}
          title="Everyone"
          sub={overview.everyone.length ? summary(overview.everyone) : "Nothing shared with everyone"}
          current={selected === EVERYONE}
          onClick={() => go({ person: EVERYONE })}
        />
      )}
      {jobs.map((job) => (
        <JobRow key={job.id} job={job} />
      ))}
      {overview.people.map((p) => (
        <ListRow key={p.name} mark={<PersonMark person={p} />} title={p.display} sub={<PersonLine person={p} />} current={selected === p.name} onClick={() => go({ person: p.name })} />
      ))}
      {overview.admin && overview.people.length === 0 && !jobs.length && (
        <div className="people-list__empty">
          <p className="small muted">Each person gets their own Vendetta on this computer, with their own chats. Their agents run in containers.</p>
          <Button size="sm" icon={<Plus size={14} />} onClick={onAdd}>
            Add person
          </Button>
        </div>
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
    <div className={cx("people-row is-job", job.state === "failed" && "is-failed")} aria-label={jobTitle(job)}>
      <span className="people-mark">{job.state === "running" ? <Spinner size={14} label="Working" /> : <UserRound size={16} aria-hidden />}</span>
      <span className="people-row__main">
        <span className="people-row__title">{jobTitle(job)}</span>
        <span className={cx("people-row__sub", job.state === "failed" && "tone-alarm-text")}>{job.state === "failed" ? "Didn’t finish" : job.step_label ?? "Starting"}</span>
      </span>
    </div>
  );
}

type Tone = "live" | "ask" | "off";
function toneOf(p: OverviewPerson): Tone {
  if (p.status !== "online") return "off";
  return p.address.state === "fix" ? "ask" : "live";
}
const STATUS_WORDS: Record<Tone, string> = { live: "Online", ask: "Address not live yet", off: "Offline" };

function PersonMark({ person, large }: { person: OverviewPerson; large?: boolean }) {
  return (
    <span className={cx("people-mark is-person", large && "is-large")} aria-hidden>
      {person.display.slice(0, 1).toUpperCase()}
      <i className={cx("people-dot", `is-${toneOf(person)}`)} />
    </span>
  );
}

function PersonLine({ person }: { person: OverviewPerson }) {
  const tone = toneOf(person);
  if (tone === "ask") return <span className="tone-ask-text">Address not live yet</span>;
  if (tone === "off") return <span>Offline · {summary(person.sharing)}</span>;
  const theirs = person.projects.filter((p) => !p.mine).length;
  return (
    <>
      {summary(person.sharing)}
      {theirs ? ` · ${plural(theirs, "project")}` : ""}
    </>
  );
}

// MARK: Detail

function Detail({ overview, view }: { overview: Overview; view: PeopleView }) {
  if ("project" in view) {
    const info = overview.projects.find((p) => p.name === view.project && p.owner === view.owner);
    const owner = view.owner ? overview.people.find((p) => p.name === view.owner) : undefined;
    if (view.owner && !owner) return <Empty title="Not found">Nobody here is called {view.owner}.</Empty>;
    return view.owner ? <TheirProject key={`${view.owner}/${view.project}`} overview={overview} owner={owner!} project={view.project} info={info} /> : <MyProject key={view.project} overview={overview} project={view.project} info={info} />;
  }
  if (view.person === ME) return <You overview={overview} />;
  if (view.person === EVERYONE) return <EveryoneScreen overview={overview} />;
  const person = overview.people.find((p) => p.name === view.person);
  if (!person) return <Empty title="Not found">Nobody here is called {view.person}.</Empty>;
  return <PersonScreen key={person.name} overview={overview} person={person} />;
}

function PersonScreen({ overview, person }: { overview: Overview; person: OverviewPerson }) {
  const [connect, setConnect] = useState(false);
  const [fix, setFix] = useState(false);
  const [share, setShare] = useState(false);
  const [rename, setRename] = useState(false);
  const [removing, setRemoving] = useState<RemovalPlan>();
  const [confirm, setConfirm] = useState<Confirmation>();
  const busy = useApp((s) => s.sharingBusy);
  const tone = toneOf(person);
  const target: Target = { kind: "person", person: person.name };
  const update = () => void store.sharing("people", "update", { name: person.name }, `update:${person.name}`, undefined, 60);
  const setMaster = (on: boolean) => {
    const run = () => void store.sharing("people", "master", { name: person.name, on }, `master:${person.name}`).then(() => store.refreshOverview());
    if (on) return run();
    setConfirm({ title: `Stop ${person.display}’s own Master?`, message: "Their Master stops and its chats end until you turn it on again.", confirm: "Turn off", danger: true, onConfirm: run });
  };
  const remove = async () => {
    const plan = await store.removalPlan("people", { name: person.name }, `remove:${person.name}`);
    if (plan) setRemoving(plan);
  };
  return (
    <article className="person-screen" aria-label={person.display}>
      <header className="person-head">
        <PersonMark person={person} large />
        <div className="person-head__text">
          <h2>{person.display}</h2>
          <span className="person-head__status">
            <i className={cx("people-dot is-inline", `is-${tone}`)} aria-hidden />
            {STATUS_WORDS[tone]}
            {person.github && <span className="muted"> · GitHub {person.github}</span>}
          </span>
        </div>
        {person.outdated && (
          <Button size="sm" icon={<Download size={14} />} busy={busy.has(`update:${person.name}`)} onClick={update}>
            Update
          </Button>
        )}
      </header>
      <div className="person-address">
        <span className="mono person-address__url" title={person.address.url}>
          {person.address.url}
        </span>
        <Button size="sm" variant="ghost" icon={<Copy size={14} />} onClick={() => copyText(person.address.url, "Address")}>
          Copy
        </Button>
        <Button size="sm" variant="primary" icon={<QrIcon size={14} />} onClick={() => setConnect(true)}>
          Connect a device
        </Button>
      </div>
      {person.address.state === "fix" && (
        <div className="person-fix" role="status">
          <i className="people-dot is-inline is-ask" aria-hidden />
          <span className="person-fix__text">The address isn’t live yet. It needs approving in Tailscale.</span>
          <Button size="sm" onClick={() => setFix(true)}>
            Fix
          </Button>
        </div>
      )}
      <div className="person-cols">
        <div className="person-cols__col">
          <SectionLabel title="Projects" />
          <div className="q-group">
            {person.projects.map((p) => (
              <ProjectRow key={`${p.mine}/${p.name}`} person={person} project={p} />
            ))}
            {overview.admin && (
              <button type="button" className="q-grow is-add" onClick={() => setShare(true)}>
                <Plus size={15} aria-hidden /> Share a project with {person.display}
              </button>
            )}
          </div>
          {overview.admin && (
            <>
              <SectionLabel title={person.display} />
              <div className="q-group">
                <div className="q-grow">
                  <span className="q-grow__main">
                    <span className="q-grow__title">Their own Master</span>
                    <span className="q-grow__sub">An agent of theirs that runs as you</span>
                  </span>
                  <Switch checked={person.master} label="Their own Master" disabled={busy.has(`master:${person.name}`)} onChange={setMaster} />
                </div>
                <button type="button" className="q-grow" onClick={() => setRename(true)}>
                  <span className="q-grow__main">
                    <span className="q-grow__title">Rename</span>
                  </span>
                  <ChevronRight size={15} className="q-grow__chev" aria-hidden />
                </button>
                <button type="button" className="q-grow is-danger" disabled={busy.has(`remove:${person.name}`)} onClick={() => void remove()}>
                  Remove {person.display}
                </button>
              </div>
            </>
          )}
        </div>
        <div className="person-cols__col">
          <SharingList target={target} items={person.sharing} who={person.display} caption={`For every project ${person.display} makes, and ${person.display}’s Master.`} editable={overview.admin} />
        </div>
      </div>
      {connect && <ConnectDialog person={person} onClose={() => setConnect(false)} />}
      {fix && <FixDialog person={person} onClose={() => setFix(false)} />}
      {share && <ShareProjectDialog overview={overview} person={person.name} onClose={() => setShare(false)} />}
      {rename && <RenameDialog name={person.name} display={person.display} onClose={() => setRename(false)} />}
      {removing && <RemoveDialog name={person.name} display={person.display} plan={removing} onClose={() => setRemoving(undefined)} />}
      {confirm && <ConfirmDialog confirmation={confirm} onClose={() => setConfirm(undefined)} />}
    </article>
  );
}

function ProjectRow({ person, project }: { person: OverviewPerson; project: { name: string; mine: boolean; shared: boolean } }) {
  const sub = project.mine ? `Yours · ${person.display} can open it` : project.shared ? `${person.display}’s · shared with you` : `${person.display}’s`;
  return (
    <button type="button" className="q-grow" onClick={() => go(project.mine ? { project: project.name } : { project: project.name, owner: person.name })}>
      <span className="q-grow__icon">
        <FolderGit2 size={16} aria-hidden />
      </span>
      <span className="q-grow__main">
        <span className="q-grow__title">{project.name}</span>
        <span className="q-grow__sub">{sub}</span>
      </span>
      {project.shared && <span className="q-chip">{project.mine ? "Shared" : "With you"}</span>}
      <ChevronRight size={15} className="q-grow__chev" aria-hidden />
    </button>
  );
}

function You({ overview }: { overview: Overview }) {
  const mine = overview.projects.filter((p) => !p.owner);
  const received = overview.projects.filter((p) => p.owner && overview.people.some((x) => x.name === p.owner && x.projects.some((q) => q.name === p.name && q.shared)));
  const name = (n: string) => overview.people.find((p) => p.name === n)?.display ?? n;
  return (
    <article className="person-screen" aria-label="You">
      <header className="person-head">
        <span className="people-mark is-large">
          <UserRound size={22} aria-hidden />
        </span>
        <div className="person-head__text">
          <h2>{overview.me.display}</h2>
          <span className="person-head__status muted">Your projects and who can open them</span>
        </div>
      </header>
      <div className="person-cols is-single">
        <div className="person-cols__col">
          <SectionLabel title="Your projects" />
          <div className="q-group">
            {mine.length === 0 && <p className="q-group__empty">No container projects yet. A project in a container can be shared.</p>}
            {mine.map((p) => (
              <button key={p.name} type="button" className="q-grow" onClick={() => go({ project: p.name })}>
                <span className="q-grow__icon">
                  <FolderGit2 size={16} aria-hidden />
                </span>
                <span className="q-grow__main">
                  <span className="q-grow__title">{p.name}</span>
                  <span className="q-grow__sub">{p.sharedWith.length ? `Shared with ${p.sharedWith.map(name).join(", ")}` : "Only you"}</span>
                </span>
                <ChevronRight size={15} className="q-grow__chev" aria-hidden />
              </button>
            ))}
          </div>
          {received.length > 0 && (
            <>
              <SectionLabel title="Shared with you" />
              <div className="q-group">
                {received.map((p) => (
                  <button key={`${p.owner}/${p.name}`} type="button" className="q-grow" onClick={() => go({ project: p.name, owner: p.owner })}>
                    <span className="q-grow__icon">
                      <FolderGit2 size={16} aria-hidden />
                    </span>
                    <span className="q-grow__main">
                      <span className="q-grow__title">{p.name}</span>
                      <span className="q-grow__sub">{name(p.owner!)}’s</span>
                    </span>
                    <ChevronRight size={15} className="q-grow__chev" aria-hidden />
                  </button>
                ))}
              </div>
            </>
          )}
        </div>
      </div>
    </article>
  );
}

function EveryoneScreen({ overview }: { overview: Overview }) {
  return (
    <article className="person-screen" aria-label="Everyone">
      <header className="person-head">
        <span className="people-mark is-large">
          <UsersRound size={22} aria-hidden />
        </span>
        <div className="person-head__text">
          <h2>Everyone</h2>
          <span className="person-head__status muted">{plural(overview.people.length, "person", "people")} now, and anyone you add later</span>
        </div>
      </header>
      <div className="person-cols is-single">
        <div className="person-cols__col">
          <SharingList target={{ kind: "everyone" }} items={overview.everyone} who="everyone" caption="For every person and every container project, yours too." editable={overview.admin} />
        </div>
      </div>
    </article>
  );
}

function MyProject({ overview, project, info }: { overview: Overview; project: string; info?: ProjectInfo }) {
  const [share, setShare] = useState(false);
  const [confirm, setConfirm] = useState<Confirmation>();
  const shares = useApp((s) => s.state.shares?.given);
  if (!info) return <Empty title={`${project} isn’t shared`}>Only a project in a container can be shared.</Empty>;
  const name = (n: string) => overview.people.find((p) => p.name === n)?.display ?? n;
  const target: Target = { kind: "project", project };
  return (
    <article className="person-screen" aria-label={`${project} sharing`}>
      <header className="person-head">
        <span className="people-mark is-large">
          <FolderGit2 size={20} aria-hidden />
        </span>
        <div className="person-head__text">
          <h2>{project}</h2>
          <span className="person-head__status muted">
            Yours · <Container size={12} aria-hidden /> container
          </span>
        </div>
      </header>
      <div className="person-cols is-single">
        <div className="person-cols__col">
          <SectionLabel title="Shared with" />
          <div className="q-group">
            {info.sharedWith.map((n) => {
              const share = shares?.find((s) => s.project === project && s.person === n);
              const person = overview.people.find((p) => p.name === n);
              return (
                <div key={n} className="q-grow">
                  {person ? <PersonMark person={person} /> : <UserRound size={16} aria-hidden />}
                  <span className="q-grow__main">
                    <button type="button" className="q-grow__title is-link" onClick={() => go({ person: n })}>
                      {name(n)}
                    </button>
                  </span>
                  {share && (
                    <Button size="sm" variant="ghost" onClick={() => setConfirm(unshareConfirmation(share))}>
                      Stop sharing
                    </Button>
                  )}
                </div>
              );
            })}
            {overview.admin && (
              <button type="button" className="q-grow is-add" onClick={() => setShare(true)}>
                <Plus size={15} aria-hidden /> Share with someone
              </button>
            )}
          </div>
          <SharingList target={target} items={info.sharing} who={project} caption={`For agents in ${project}, whoever starts them. Claude and Git are your own login.`} kinds={["skill", "mcp", "pass"]} editable={overview.admin} />
        </div>
      </div>
      {share && <ShareProjectDialog overview={overview} project={project} onClose={() => setShare(false)} />}
      {confirm && <ConfirmDialog confirmation={confirm} onClose={() => setConfirm(undefined)} />}
    </article>
  );
}

function TheirProject({ overview, owner, project, info }: { overview: Overview; owner: OverviewPerson; project: string; info?: ProjectInfo }) {
  const [confirm, setConfirm] = useState<Confirmation>();
  const [adding, setAdding] = useState(false);
  const [picker, setPicker] = useState<PickerKind>();
  const leave = useLeave();
  const received = useApp((s) => s.state.shares?.received.find((r) => r.person === owner.name && r.project === project));
  const group = useApp((s) => (received?.group ? s.state.groups[received.group] : undefined));
  const items = info?.sharing ?? owner.sharing;
  const from = items.filter((i) => i.from !== "project");
  const extra = items.filter((i) => i.from === "project");
  const target: Target = { kind: "project", project, owner: owner.name };
  const extraKinds = (["claude", "git", "voice"] as const).filter((k) => extra.some((i) => i.what === k));
  const pickers = (["skill", "mcp", "pass"] as const).filter((k) => ofKind(extra, k).length);
  const offer = [...(["claude", "git", "voice"] as const).filter((k) => !from.some((i) => i.what === k) && !extraKinds.includes(k)), ...(["skill", "mcp", "pass"] as const).filter((k) => !pickers.includes(k))];
  return (
    <article className="person-screen" aria-label={`${project} sharing`}>
      <header className="person-head">
        <span className="people-mark is-large">
          <FolderGit2 size={20} aria-hidden />
        </span>
        <div className="person-head__text">
          <h2>{project}</h2>
          <span className="person-head__status muted">
            {owner.display}’s{received ? " · shared with you" : ""} · <Container size={12} aria-hidden /> container
          </span>
        </div>
      </header>
      <div className="person-cols is-single">
        <div className="person-cols__col">
          <SectionLabel title={`From ${owner.display}`} />
          <p className="q-caption">Everything {owner.display} has applies here.</p>
          <div className="people-chips" aria-label={`From ${owner.display}`}>
            {from.length === 0 && <span className="muted small">Nothing yet</span>}
            {from.map((i) => (
              <span key={`${i.from}/${i.what}`} className="q-chip is-dim" title={i.from === "everyone" ? "From Everyone" : `From ${owner.display}`}>
                <KindIcon kind={kindOf(i.what)} /> {i.label}
              </span>
            ))}
          </div>
          {overview.admin && (
            <>
              <SectionLabel title={`Extra for ${project}`} />
              <div className="q-group">
                {extraKinds.map((k) => (
                  <BasicRow key={k} kind={k} target={target} items={extra} />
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
          {received && (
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
                <button type="button" className="q-grow is-danger" onClick={() => setConfirm(leaveConfirmation(received, leave))}>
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
            {offer.map((k) =>
              k === "claude" || k === "git" || k === "voice" ? (
                <button
                  key={k}
                  type="button"
                  className="q-grow"
                  onClick={() => {
                    setAdding(false);
                    void store.sharingSet(target, k, true, BASIC[k].label);
                  }}
                >
                  <span className="q-grow__icon">{BASIC[k].icon}</span>
                  <span className="q-grow__main">
                    <span className="q-grow__title">{BASIC[k].label}</span>
                    <span className="q-grow__sub">{BASIC[k].sub}</span>
                  </span>
                </button>
              ) : (
                <button
                  key={k}
                  type="button"
                  className="q-grow"
                  onClick={() => {
                    setAdding(false);
                    setPicker(k);
                  }}
                >
                  <span className="q-grow__icon">{PICKER[k].icon}</span>
                  <span className="q-grow__main">
                    <span className="q-grow__title">{PICKER[k].title}</span>
                  </span>
                  <ChevronRight size={15} className="q-grow__chev" aria-hidden />
                </button>
              ),
            )}
          </div>
        </Dialog>
      )}
      {picker && <PickerDialog kind={picker} target={target} items={items} who={project} approver={owner.display} onClose={() => setPicker(undefined)} />}
      {confirm && <ConfirmDialog confirmation={confirm} onClose={() => setConfirm(undefined)} />}
    </article>
  );
}

function offerWords(kinds: readonly string[]): string {
  const words = kinds.map((k) => (k in BASIC ? BASIC[k as keyof typeof BASIC].label : PICKER[k as PickerKind].title));
  return words.length <= 3 ? words.join(", ").replace(/, ([^,]*)$/, " or $1") : `${words.slice(0, 2).join(", ")}, or more`;
}

// MARK: Sharing list

const BASIC = {
  claude: { label: "Claude", sub: "Your login, through you", icon: <Sparkles size={16} aria-hidden /> },
  git: { label: "Git", sub: "Your git hosts, through you", icon: <GitBranch size={16} aria-hidden /> },
  voice: { label: "Voice", sub: "Transcription and reading aloud", icon: <Mic size={16} aria-hidden /> },
} as const;
const PICKER: Record<PickerKind, { title: string; icon: React.ReactNode; noun: string }> = {
  skill: { title: "Skills", icon: <ScrollText size={16} aria-hidden />, noun: "skills" },
  mcp: { title: "MCP servers", icon: <Plug size={16} aria-hidden />, noun: "MCP servers" },
  pass: { title: "Passwords", icon: <KeyRound size={16} aria-hidden />, noun: "passwords" },
};

function KindIcon({ kind }: { kind: string }) {
  const size = 12;
  if (kind === "claude") return <Sparkles size={size} aria-hidden />;
  if (kind === "git") return <GitBranch size={size} aria-hidden />;
  if (kind === "voice") return <Mic size={size} aria-hidden />;
  if (kind === "skill") return <ScrollText size={size} aria-hidden />;
  if (kind === "mcp") return <Plug size={size} aria-hidden />;
  if (kind === "vault" || kind === "item") return <KeyRound size={size} aria-hidden />;
  return <Globe size={size} aria-hidden />;
}

/**
 * One Sharing list: Claude, Git, Voice as switches, then Skills, MCP servers,
 * and Passwords, each opening its picker. Items from Everyone show on, and say so.
 */
function SharingList({ target, items, who, caption, kinds, editable }: { target: Target; items: SharedItem[]; who: string; caption: string; kinds?: PickerKind[]; editable: boolean }) {
  const [picker, setPicker] = useState<PickerKind>();
  const shown = kinds ?? ["skill", "mcp", "pass"];
  const basics = !kinds;
  return (
    <section aria-label="Sharing">
      <SectionLabel title="Sharing" />
      <p className="q-caption">{caption}</p>
      <div className="q-group">
        {basics && (["claude", "git", "voice"] as const).map((k) => <BasicRow key={k} kind={k} target={target} items={items} disabled={!editable} />)}
        {shown.map((k) => (
          <PickerRow key={k} kind={k} items={items} onOpen={editable ? () => setPicker(k) : undefined} />
        ))}
      </div>
      {picker && <PickerDialog kind={picker} target={target} items={items} who={who} approver={target.kind === "person" ? who : undefined} onClose={() => setPicker(undefined)} />}
    </section>
  );
}

function BasicRow({ kind, target, items, disabled }: { kind: keyof typeof BASIC; target: Target; items: SharedItem[]; disabled?: boolean }) {
  const own = target.kind === "everyone" ? "everyone" : target.kind === "person" ? "person" : "project";
  const mine = items.some((i) => i.what === kind && i.from === own);
  const inherited = items.find((i) => i.what === kind && i.from !== own);
  const busy = useApp((s) => s.sharingBusy.has(`set:${kind}`));
  const b = BASIC[kind];
  return (
    <div className={cx("q-grow", inherited && !mine && "is-inherited")}>
      <span className="q-grow__icon">{b.icon}</span>
      <span className="q-grow__main">
        <span className="q-grow__title">{b.label}</span>
        <span className="q-grow__sub">{inherited && !mine ? (inherited.from === "everyone" ? "On for everyone" : "From their own list") : b.sub}</span>
      </span>
      <Switch checked={mine || !!inherited} label={b.label} disabled={disabled || busy || (!!inherited && !mine)} onChange={(on) => void store.sharingSet(target, kind, on, b.label)} />
    </div>
  );
}

function PickerRow({ kind, items, onOpen }: { kind: PickerKind; items: SharedItem[]; onOpen?: () => void }) {
  const of = ofKind(items, kind);
  const own = of.filter((i) => i.from !== "everyone");
  const everyone = of.filter((i) => i.from === "everyone" && !own.some((o) => o.what === i.what));
  const p = PICKER[kind];
  const names = own.slice(0, 2).map((i) => i.label).join(", ") + (own.length > 2 ? ` +${own.length - 2}` : "");
  const sub = [names, everyone.length ? `${everyone.length} from Everyone` : ""].filter(Boolean).join(" · ") || (kind === "mcp" ? "None · they act as you" : "None");
  const count = own.length + everyone.length;
  const Tag = onOpen ? "button" : "div";
  return (
    <Tag type={onOpen ? "button" : undefined} className="q-grow" onClick={onOpen} aria-label={onOpen ? `${p.title}: ${count || "none"}` : undefined}>
      <span className="q-grow__icon">{p.icon}</span>
      <span className="q-grow__main">
        <span className="q-grow__title">{p.title}</span>
        <span className="q-grow__sub">{sub}</span>
      </span>
      <span className="q-grow__value num">{count || ""}</span>
      {onOpen && <ChevronRight size={15} className="q-grow__chev" aria-hidden />}
    </Tag>
  );
}

// MARK: Pickers

/** Search, tick, done: what of mine a target gets, with what it has from elsewhere ticked and marked. */
function PickerDialog({ kind, target, items, who, approver, onClose }: { kind: PickerKind; target: Target; items: SharedItem[]; who: string; approver?: string; onClose: () => void }) {
  const [sources, setSources] = useState<SourceEntry[] | string>();
  const [query, setQuery] = useState("");
  const [found, setFound] = useState<SourceEntry[]>();
  const live = useApp((s) => {
    const o = s.overview;
    if (!o) return items;
    if (target.kind === "everyone") return o.everyone;
    if (target.kind === "person") return o.people.find((p) => p.name === target.person)?.sharing ?? items;
    return o.projects.find((p) => p.name === target.project && p.owner === target.owner)?.sharing ?? items;
  });
  const own = target.kind === "everyone" ? "everyone" : target.kind === "person" ? "person" : "project";
  useEffect(() => {
    void store.sharingSources(kind, target).then(setSources);
  }, []);
  // Single items are searched for; the ones shared already list without a search.
  useEffect(() => {
    if (kind !== "pass" || !query.trim()) return setFound(undefined);
    const t = setTimeout(() => void store.sharingSources("item", target, query.trim()).then((r) => setFound(typeof r === "string" ? [] : r)), 200);
    return () => clearTimeout(t);
  }, [query]);
  const p = PICKER[kind];
  const title = target.kind === "everyone" ? `${p.title} for everyone` : `${p.title} for ${who}`;
  const tick = (e: SourceEntry, on: boolean) => void store.sharingSet(target, e.what, on, e.label);
  const row = (e: SourceEntry) => {
    const mine = live.some((i) => i.what === e.what && i.from === own);
    const other = live.find((i) => i.what === e.what && i.from !== own);
    const locked = !!other && !mine;
    const ticked = mine || !!other;
    const sub = e.refused ?? e.clash ?? (e.count !== undefined ? plural(e.count, "item") : e.detail);
    return (
      <label key={e.what} className={cx("q-grow picker-row", e.refused && "is-refused", locked && "is-inherited")}>
        <input type="checkbox" className="picker-row__box" checked={ticked} disabled={locked || (!!e.refused && !mine)} onChange={(ev) => tick(e, ev.target.checked)} aria-label={e.label} />
        <span className="picker-row__tick" aria-hidden>
          {ticked && <Check size={12} strokeWidth={3} />}
        </span>
        <span className="q-grow__main">
          <span className="q-grow__title">{e.label}</span>
          {sub && <span className={cx("q-grow__sub", e.refused && "tone-alarm-text", e.clash && "tone-ask-text")}>{sub}</span>}
        </span>
        {locked && <span className="q-chip is-dim">{other!.from === "everyone" ? "Everyone" : other!.from === "person" ? "Theirs" : "Project"}</span>}
      </label>
    );
  };
  const list = typeof sources === "object" ? sources : [];
  const q = query.trim().toLowerCase();
  const matching = kind === "pass" ? list : list.filter((e) => !q || e.label.toLowerCase().includes(q) || (e.detail ?? "").toLowerCase().includes(q));
  const singles = ofKind(live, "pass").filter((i) => kindOf(i.what) === "item").map((i): SourceEntry => ({ what: i.what, label: i.label }));
  const foot =
    kind === "pass"
      ? `${target.kind === "everyone" ? "Their" : `${who}’s`} agents ask when they need one; ${approver ?? "you"} approve${approver ? "s" : ""}. Your Proton sign-in never leaves you.`
      : "Shared at once. Running chats pick it up when idle.";
  return (
    <Dialog title={title} onClose={onClose} className="picker" footer={<Button variant="primary" onClick={onClose}>Done</Button>}>
      <label className="search picker__search">
        <Search size={15} aria-hidden />
        <input type="search" value={query} onChange={(e) => setQuery(e.target.value)} placeholder={kind === "pass" ? "Search items" : `Search ${list.length || ""} ${p.noun}`.replace("  ", " ")} aria-label={`Search ${p.noun}`} autoFocus={finePointer()} />
      </label>
      {sources === undefined && <SkeletonRows count={4} label="Loading" />}
      {typeof sources === "string" && <p className="tone-alarm-text small">{sources}</p>}
      {kind !== "pass" && typeof sources === "object" && (
        <div className="q-group">
          {matching.map(row)}
          {matching.length === 0 && <p className="q-group__empty">{q ? `No ${p.noun} match “${query}”.` : `You have no ${p.noun} to share.`}</p>}
        </div>
      )}
      {kind === "pass" && typeof sources === "object" && (
        <>
          {found ? (
            <>
              <SectionLabel title="Items" as="h3" />
              <div className="q-group">
                {found.map(row)}
                {found.length === 0 && <p className="q-group__empty">No items match “{query}”.</p>}
              </div>
            </>
          ) : (
            <>
              <SectionLabel title="Whole vaults" as="h3" />
              <div className="q-group">{list.map(row)}</div>
              <SectionLabel title="Single items" as="h3" />
              <div className="q-group">
                {singles.map(row)}
                {singles.length === 0 && <p className="q-group__empty">Search above to share one item.</p>}
              </div>
            </>
          )}
        </>
      )}
      <p className="q-caption picker__foot">{foot}</p>
    </Dialog>
  );
}

// MARK: Connect and Fix

function copyText(text: string, what: string) {
  void navigator.clipboard?.writeText(text).then(() => store.showToast(`${what} copied`));
}

/** What a person needs to sign a device in: the address, a code, its QR, and an invite to send. */
function ConnectCard({ person, display, address, pairing, onNewCode, busy }: { person: string; display: string; address: string; pairing?: Pairing; onNewCode: () => void; busy: boolean }) {
  const url = pairing?.web_url || address;
  const invite = pairing ? `Open ${url} on your phone or computer and enter the code ${pairing.code}.` : "";
  return (
    <div className="connect" aria-label={`Connect ${display}`}>
      <p className="q-caption">On their phone or computer, open the address and enter the code.</p>
      <div className="connect__address">
        <span className="mono">{url}</span>
        <Button size="sm" variant="ghost" label="Copy address" icon={<Copy size={14} />} onClick={() => copyText(url, "Address")} />
      </div>
      {pairing ? (
        <>
          <div className="connect__code mono" aria-label="Code">
            {pairing.code}
          </div>
          <QrCode text={pairing.qr || pairing.code} size={168} />
        </>
      ) : (
        <SkeletonRows count={2} label="Making a code" />
      )}
      <div className="connect__actions">
        <Button busy={busy} onClick={onNewCode}>
          New code
        </Button>
        <Button variant="primary" icon={<Copy size={14} />} disabled={!pairing} onClick={() => copyText(invite, "Invite")}>
          Copy invite
        </Button>
      </div>
      <p className="q-caption">Their device needs your tailnet: invite {display} in Tailscale first.</p>
      <span hidden>{person}</span>
    </div>
  );
}

function ConnectDialog({ person, onClose }: { person: OverviewPerson; onClose: () => void }) {
  const [pairing, setPairing] = useState<Pairing>();
  const busy = useApp((s) => s.sharingBusy.has(`pair:${person.name}`));
  const make = async () => {
    const p = await store.pairPerson(person.name);
    if (p) setPairing(p);
  };
  useEffect(() => {
    void make();
  }, []);
  return (
    <Dialog title="Connect a device" onClose={onClose} className="connect-dialog">
      <ConnectCard person={person.name} display={person.display} address={person.address.url} pairing={pairing} busy={busy} onNewCode={() => void make()} />
    </Dialog>
  );
}

function FixDialog({ person, onClose }: { person: OverviewPerson; onClose: () => void }) {
  return (
    <Dialog title={`Fix ${person.display}’s address`} onClose={onClose} className="fix-dialog">
      <p className="q-caption mono">{person.address.url}</p>
      <div className="q-group">
        {person.address.steps.map((s, i) => (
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
      {person.address.note && <p className="q-caption">{person.address.note}</p>}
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
    .replace(/-+$/, "")
    .slice(0, 31)
    .replace(/-+$/, "");
}

/** Add person: a name, then one progress line, then the Connect card. */
function AddPersonFlow({ onClose }: { onClose: () => void }) {
  const [typed, setTyped] = useState("");
  const [id, setId] = useState<string>();
  const [pairing, setPairing] = useState<Pairing>();
  const [details, setDetails] = useState(false);
  const job = useJob(id);
  const display = typed.trim();
  const name = personName(display);
  const people = useApp((s) => s.overview?.people);
  const busy = useApp((s) => s.sharingBusy.has("add") || s.sharingBusy.has(`pair:${name}`));
  const taken = !!name && ((people ?? []).some((p) => p.name === name || p.display.toLowerCase() === display.toLowerCase()) || name === store.overview?.me.name);
  const ok = validPersonName(name) && validDisplayName(display) && !taken;
  const start = async () => {
    const outcome = await store.sharing("people", "add", { name, display_name: display }, "add", undefined, 60);
    setId(jobId(outcome));
  };
  useEffect(() => {
    if (job?.state === "done" && !pairing) {
      void store.refreshOverview();
      if (job.pairing) setPairing(job.pairing);
      else void store.pairPerson(name).then((p) => p && setPairing(p));
    }
  }, [job?.state]);
  const ready = job?.state === "done";
  const steps = job ? job.steps.length : 0;
  const at = job?.step ? job.steps.indexOf(job.step) + 1 : 0;
  return (
    <Dialog
      title={ready ? `${display} is ready` : job ? `Setting up ${display}` : "Add a person"}
      onClose={onClose}
      className="add-person"
      footer={
        ready ? (
          <Button variant="primary" onClick={onClose}>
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
          <span className={cx("field__help", display && (!ok ? "is-error" : ""))} aria-live="polite">
            {taken ? "Someone is already called that." : display && !ok ? "Start with a letter; up to 40 characters, no quotes." : "They get Claude, Git, Voice, and their own Master. You can change it after."}
          </span>
        </label>
      )}
      {job && !ready && (
        <div className="add-progress" aria-label={`${job.step_label ?? "Starting"}: ${job.state}`}>
          <div className="add-progress__bar" aria-hidden>
            <span style={{ width: `${job.state === "failed" ? 100 : Math.max(6, (at / Math.max(1, steps)) * 100)}%` }} className={cx(job.state === "failed" && "is-failed")} />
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
      {ready && <ConnectCard person={name} display={display} address={pairing?.web_url ?? ""} pairing={pairing} busy={busy} onNewCode={() => void store.pairPerson(name).then((p) => p && setPairing(p))} />}
    </Dialog>
  );
}

// MARK: Share a project

/**
 * Shares one of my projects with someone. From a project, pick the person;
 * from a person, pick the project. A project on this computer, not in a
 * container, moves into one first.
 */
function ShareProjectDialog({ overview, project, person, onClose }: { overview: Overview; project?: string; person?: string; onClose: () => void }) {
  const groups = useApp((s) => s.state.groups);
  const containers = useApp((s) => s.containers[""]);
  const busy = useApp((s) => s.sharingBusy);
  const [moving, setMoving] = useState<string>();
  const name = (n: string) => overview.people.find((p) => p.name === n)?.display ?? n;
  const share = async (proj: string, to: string) => {
    const outcome = await store.changeShare("share", { project: proj, person: to }, `Shared ${proj} with ${name(to)}`);
    if (outcome.kind === "done") onClose();
  };
  const mine = overview.projects.filter((p) => !p.owner);
  // Projects of mine on this computer, not in a container: they move into one first.
  const host = useMemo(() => {
    const inContainer = new Set([...mine.map((p) => p.name), ...(containers ?? []).map((c) => c.name)]);
    return [...new Set(Object.values(groups).filter((g) => !g.sharedBy && !g.machine && !inContainer.has(g.name)).map((g) => g.name))].sort();
  }, [groups, containers, mine.length]);
  if (moving) return <ContainerDialog existing={moving} onClose={onClose} />;
  if (project) {
    const info = mine.find((p) => p.name === project);
    const choices = overview.people.filter((p) => !info?.sharedWith.includes(p.name));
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
        <p className="q-caption">They can open {project}, start agents in it, and answer them. It uses {project}’s own Sharing list.</p>
        <div className="q-group">
          {choices.length === 0 && <p className="q-group__empty">{overview.people.length ? "Everyone here has it already." : "Nobody else is on this computer yet."}</p>}
          {choices.map((p) => (
            <button key={p.name} type="button" className="q-grow" disabled={busy.has(`share:share:${project}`)} onClick={() => void share(project, p.name)}>
              <PersonMark person={p} />
              <span className="q-grow__main">
                <span className="q-grow__title">{p.display}</span>
                {p.status !== "online" && <span className="q-grow__sub">Offline: they see it once back</span>}
              </span>
              <ChevronRight size={15} className="q-grow__chev" aria-hidden />
            </button>
          ))}
        </div>
      </Dialog>
    );
  }
  const to = person!;
  const choices = mine.filter((p) => !p.sharedWith.includes(to));
  return (
    <Dialog title={`Share a project with ${name(to)}`} onClose={onClose} className="share-pick">
      <p className="q-caption">{name(to)} can open it, start agents in it, and answer them. It uses the project’s own Sharing list.</p>
      <div className="q-group">
        {choices.map((p) => (
          <button key={p.name} type="button" className="q-grow" disabled={busy.has(`share:share:${p.name}`)} onClick={() => void share(p.name, to)}>
            <span className="q-grow__icon">
              <FolderGit2 size={16} aria-hidden />
            </span>
            <span className="q-grow__main">
              <span className="q-grow__title">{p.name}</span>
              <span className="q-grow__sub">
                <Container size={11} aria-hidden /> container{p.sharedWith.length ? ` · shared with ${p.sharedWith.map(name).join(", ")}` : ""}
              </span>
            </span>
            <ChevronRight size={15} className="q-grow__chev" aria-hidden />
          </button>
        ))}
        {host.map((h) => (
          <button key={h} type="button" className="q-grow" onClick={() => setMoving(h)}>
            <span className="q-grow__icon">
              <FolderGit2 size={16} aria-hidden />
            </span>
            <span className="q-grow__main">
              <span className="q-grow__title">{h}</span>
              <span className="q-grow__sub">On this computer · Move into a container first</span>
            </span>
            <ChevronRight size={15} className="q-grow__chev" aria-hidden />
          </button>
        ))}
        {choices.length === 0 && host.length === 0 && <p className="q-group__empty">Every project of yours is shared with {name(to)}.</p>}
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

function RenameDialog({ name, display, onClose }: { name: string; display: string; onClose: () => void }) {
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

function RemoveDialog({ name, display, plan, onClose }: { name: string; display: string; plan: RemovalPlan; onClose: () => void }) {
  const [typed, setTyped] = useState("");
  const [id, setId] = useState<string>();
  const job = useJob(id);
  const busy = useApp((s) => s.sharingBusy.has(`remove:${name}`));
  const leftRef = useRef(false);
  const remove = async () => {
    const outcome = await store.sharing("people", "remove", { plan: plan.plan }, `remove:${name}`, undefined, 60);
    setId(jobId(outcome));
  };
  useEffect(() => {
    if (job?.state === "done" && !leftRef.current) {
      leftRef.current = true;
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
