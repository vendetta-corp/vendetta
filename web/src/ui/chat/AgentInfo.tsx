// What there is to know of a chat's agent, opened from Details in its title's menu: what it is at, where it runs, what it runs on and
// how much of it is used, who helps it, and whom it works for. A window under the title; on a phone, a sheet.
import { ChevronDown, Copy, GitPullRequest } from "lucide-react";
import { type ReactNode, type RefObject, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { loginOffered, restartOffered } from "../../kit/chatMenu";
import { type MoveTarget, canMoveChat, currentComputer, hostMoveStatus, hostOptions } from "../../kit/chatMove";
import * as chat from "../../kit/chatState";
import type { Job } from "../../kit/jobs";
import { loginsLine, runningLogins, sameLogin, shortPath } from "../../kit/launch";
import { chatNotes, permissionModeLabel } from "../../kit/rust";
import { type Topic, sandboxDown, stateLabel } from "../../kit/models";
import { outOfReach } from "../../kit/rowLook";
import { loginRestarts } from "../../kit/restart";
import { groupTitle } from "../../kit/sharing";
import { managersOf, teamOrder } from "../../kit/teams";
import { type AgentInfo, contextLine, percentOf, providerName, recordedAgo, tokens } from "../../kit/usage";
import { ago, staleFor } from "../../kit/words";
import { osName, workerIcon } from "../../kit/workers";
import { store, useApp } from "../../model/store";
import { Button, ChatPicture, type Confirmation, Dialog, Menu, type MenuItem, ProviderIcon, SANDBOX_DOWN, Spinner, StateGlyph, TopicGlyph, WorkerGlyph, cx, separator, useMenu, useShown } from "../common";
import { ModelPicks } from "../ModelPicks";
import { MoveDialog } from "../MoveDialog";
import { StartStatus } from "../Start";
import { JobList, JobSheet, SubagentList } from "../Subagents";
import { Limits, Meter, limitsTitle, useAgentInfo } from "../Usage";
import { forceStopConfirmation, restartAgent, stopConfirmation, useStopControl, useUpdateLabel } from "../chatActions";
import { useMinute } from "../minute";
import { useOwnName } from "../newAgentForm";
import { LoginMenu } from "../picks";
import { copyToClipboard } from "../plugin/Forward";
import { useRowWords } from "../rowWords";
import { isTextField, usePhone } from "../viewport";
import { Since, useStrip } from "./strip";

/** Team members listed before "Show all". */
const MEMBERS = 6;

function Group({ title, note, children, className }: { title?: string; note?: ReactNode; children: ReactNode; className?: string }) {
  return (
    <section className={cx("about__group", className)} aria-label={title}>
      {title && (
        <h3 className="about__title">
          {title}
          {note && <span className="about__note">{note}</span>}
        </h3>
      )}
      {children}
    </section>
  );
}

function Row({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="about__row">
      <dt>{label}</dt>
      <dd>{children}</dd>
    </div>
  );
}

/** The host it runs on; where the chat can move, a dropdown of the owner's computers. */
function Host({ topic, info, away }: { topic: string; info: Topic; away: boolean }) {
  const menu = useMenu();
  const button = useRef<HTMLButtonElement>(null);
  const [items, setItems] = useState<MenuItem[]>([]);
  const [moveTarget, setMoveTarget] = useState<MoveTarget | null>(null);
  const { id } = info.worker!;
  const name = useApp((s) => s.workerNameOf(info.worker));
  const icon = useApp((s) => s.listedWorkerIconOf(id));
  const run = useApp((s) => s.runOf(id));
  const workers = useApp((s) => s.workerList);
  const pairedWorker = useApp((s) => s.pairedWorker);
  const harnesses = useApp((s) => s.harnesses);
  const moveUnsupported = useApp((s) => s.moveUnsupported);
  const moving = useApp((s) => s.movingChats.get(topic));
  const os = useApp((s) => osName(s.workerList.find((w) => w.id === id)?.os));
  const project = useApp((s) => (info.group && !info.shared ? s.state.groups[info.group]?.name : undefined));
  const record = useApp((s) => (project ? s.projectRecord(project) : undefined));
  const movable = useMemo(
    () =>
      canMoveChat(workers, harnesses, {
        provider: info.provider,
        topicWorkerId: id,
        selfWorker: pairedWorker,
        master: info.master,
        hasSandbox: !!info.sandbox,
        declared: !!info.declared,
        shared: !!info.shared,
        starting: !!info.start,
        moveUnsupported,
        moving: !!moving,
      }),
    [workers, harnesses, info.provider, id, pairedWorker, info.master, info.sandbox, info.declared, info.shared, info.start, moveUnsupported, moving],
  );
  const from = useMemo(() => currentComputer(workers, id, info.worker?.name, pairedWorker), [workers, id, info.worker?.name, pairedWorker]);
  useEffect(() => {
    if (!movable) return;
    if (!store.projects) void store.refreshProjects();
    // Re-read move state when Details opens so a second device sees a move started elsewhere.
    void store.moveAgent(topic, { from });
  }, [movable, topic, from]);
  if (!movable) {
    return (
      <>
        {icon && <WorkerGlyph icon={icon} run={run} size={14} />}
        <span>{name}</span>
        {away ? <span className="about__down">Unreachable</span> : os && <span className="about__aside">{os}</span>}
      </>
    );
  }
  const shownName = moving ? moving.to : name;
  const shownWorker = moving ? workers.find((w) => w.name === moving.to) : undefined;
  const shownIcon = moving ? (shownWorker ? workerIcon(shownWorker) : icon) : icon;
  const offered = (): MenuItem[] => {
    const projectPlaces = record && !record.chats && record.places?.length ? record.places : undefined;
    const opts = hostOptions(workers, {
      topicWorkerId: id,
      selfWorker: pairedWorker,
      movingTo: moving?.to,
      projectId: record?.id,
      projectPlaces,
    });
    const stay: MenuItem[] = moving?.from
      ? [
          {
            label: `Stay on ${moving.from}`,
            disabled: !!moving.busy,
            onSelect: () => void store.giveUpMove(topic),
          },
          separator,
        ]
      : [];
    return [
      ...stay,
      ...opts.map((opt): MenuItem => ({
        label: opt.name,
        icon: <WorkerGlyph icon={workerIcon(opt)} size={14} />,
        selected: opt.current,
        disabled: !!opt.reason,
        detail: opt.reason,
        onSelect: () => {
          if (!opt.current && !opt.reason) setMoveTarget(opt);
        },
      })),
    ];
  };
  return (
    <>
      <button
        ref={button}
        type="button"
        className="about__pick"
        onClick={(event) => {
          if (menu.open) return menu.close();
          setItems(offered());
          menu.fromButton(event);
          void store.moveAgent(topic, { from });
        }}
        aria-haspopup="menu"
        title="Change host"
      >
        {shownIcon && <WorkerGlyph icon={shownIcon} run={moving ? undefined : run} size={14} />}
        {shownName}
        <ChevronDown size={13} aria-hidden />
      </button>
      {moving ? (
        <span className="about__aside">{hostMoveStatus(moving.state, moving.waiting)}</span>
      ) : away ? (
        <span className="about__down">Unreachable</span>
      ) : (
        os && <span className="about__aside">{os}</span>
      )}
      {menu.at && <Menu items={items} at={menu.at} within={button.current?.closest("dialog")} opener={button} onClose={menu.close} title="Host" />}
      {moveTarget && <MoveDialog topic={topic} info={info} target={moveTarget} onClose={() => setMoveTarget(null)} />}
    </>
  );
}

/** Where it runs and on what. */
function Place({ topic, info, away, onChanges }: { topic: string; info: Topic; away: boolean; onChanges?: () => void }) {
  const group = useApp((s) => (info.group ? s.state.groups[info.group] : undefined));
  const { sandbox, checkout, git } = info;
  const folder = checkout?.cwd ?? checkout?.path;
  if (!info.worker && !sandbox && !group && !checkout) return null;
  const change = git && (
    <>
      {(git.added > 0 || git.removed > 0) && (
        <span className="num">
          <span className="about__added">+{git.added}</span> <span className="about__removed">−{git.removed}</span>
        </span>
      )}
      {git.pr && (
        <span className={cx("about__pull num", `is-${git.pr.state}`)}>
          <GitPullRequest size={13} aria-hidden />#{git.pr.number}
        </span>
      )}
    </>
  );
  return (
    <Group className="about__place">
      <dl>
        {info.worker && (
          <Row label="Host">
            <Host topic={topic} info={info} away={away} />
          </Row>
        )}
        {sandbox && (
          <Row label="Sandbox">
            <span>{sandbox.name}</span>
            {sandboxDown(sandbox) ? <span className="about__down">{SANDBOX_DOWN[sandbox.state as keyof typeof SANDBOX_DOWN]}</span> : <span className="about__aside">running</span>}
          </Row>
        )}
        {group && (
          <Row label="Project">
            <button type="button" className="about__link" onClick={() => store.show({ kind: "project", project: groupTitle(group) })}>
              {groupTitle(group)}
            </button>
          </Row>
        )}
        {(checkout?.branch || git) && (
          <Row label="Branch">
            <span className="about__branch" title={checkout?.branch}>
              {checkout?.branch ?? "None"}
            </span>
            {git &&
              (onChanges ? (
                <button type="button" className="about__change" title="Open its changes" onClick={onChanges}>
                  {change}
                </button>
              ) : (
                <span className="about__change">{change}</span>
              ))}
          </Row>
        )}
        {folder && (
          <Row label="Folder">
            <span className="about__folder mono" title={folder}>
              <bdi>{shortPath(folder)}</bdi>
            </span>
            <Button variant="ghost" size="sm" className="about__copy" label="Copy folder" icon={<Copy size={13} />} onClick={() => void copyToClipboard(folder)} />
          </Row>
        )}
      </dl>
    </Group>
  );
}

/** The login it runs on: a menu of those it can go on with, each of which restarts it, else in words. */
function Logins({ topic, info, facts, away, onConfirm }: { topic: string; info: Topic; facts: AgentInfo; away: boolean; onConfirm: (c: Confirmation) => void }) {
  const options = useApp((s) => s.launchOptions);
  const offered = useApp((s) => loginOffered(info, away, s.state.restartLogin));
  const restarting = useApp((s) => s.restarting.has(topic));
  const own = useOwnName();
  const host = useApp((s) => s.workerNameOf(info.worker));
  const { provider, login, logins } = facts;
  const entries = useMemo(
    () => (offered ? runningLogins(options, { provider, worker: info.worker?.name, own, login, logins, host }) : []),
    [offered, options, provider, info.worker?.name, own, login, logins, host],
  );
  const words = loginsLine(logins, host);
  if (!entries.length) return words ? <Row label="Login">{words}</Row> : null;
  return (
    <Row label="Login">
      <span className="model-picks" aria-busy={restarting || undefined}>
        <LoginMenu logins={entries} disabled={restarting} onPick={(picked) => !sameLogin(picked, entries.find((l) => l.selected)) && void restartAgent(topic, onConfirm, { login: picked })} />
        <span className="model-picks__why">{loginRestarts()}</span>
      </span>
    </Row>
  );
}

/** Its harness, model, effort and login; how much of its context and of the plan is used. */
function Runs({ topic, info, provider, away, onConfirm }: { topic: string; info: Topic; provider?: string; away: boolean; onConfirm: (c: Confirmation) => void }) {
  const { info: facts, error, readAt, now, refresh } = useAgentInfo(topic);
  const online = useApp((s) => s.link.kind === "online");
  const context = facts?.context;
  const percent = context?.window ? percentOf(context.used, context.window) : undefined;
  const harness = provider ?? facts?.provider;
  return (
    <>
      <Group className="about__runs">
        <dl>
          {harness && (
            <Row label="Harness">
              <ProviderIcon provider={harness} size={14} decorative />
              <span>{providerName(harness)}</span>
              {info.headless && <span className="about__aside">Headless</span>}
              {info.staleBuild && <UpdateNote topic={info} />}
            </Row>
          )}
          {/* Starting, or failed to: it has no records yet, and its state above says so. */}
          {!info.start && <Row label="Model">{facts?.supported ? <ModelPicks topic={topic} info={facts} reread={() => void refresh()} /> : facts || error ? <span className="about__aside">{error ?? "Not recorded"}</span> : <Spinner size={13} label="Reading the agent's records" />}</Row>}
          {!info.start && facts && <Logins topic={topic} info={info} facts={facts} away={away} onConfirm={onConfirm} />}
          {info.permissionMode && <Row label="Permissions">{permissionModeLabel(info.permissionMode) ?? info.permissionMode}</Row>}
          {context && (
            <Row label="Context">
              {percent === undefined ? (
                <span className="num">{contextLine(context)}</span>
              ) : (
                <>
                  <Meter percent={percent} label="Context used" text={contextLine(context)} />
                  <span className="num">{percent}%</span>
                  <span className="about__aside num">
                    {tokens(context.used)} of {tokens(context.window!)}
                  </span>
                </>
              )}
            </Row>
          )}
        </dl>
        {facts && readAt && (error || !online) && <p className="about__stale">These figures were read {recordedAgo(readAt, now)}.</p>}
      </Group>
      {!!facts?.limits.length && (
        <Group className="about__limits">
          <Limits title={limitsTitle(facts.plan)} limits={facts.limits} now={now} />
        </Group>
      )}
    </>
  );
}

function UpdateNote({ topic }: { topic: Topic }) {
  const label = useUpdateLabel(topic);
  return label ? (
    <span className="about__aside" title={label}>
      update available
    </span>
  ) : null;
}

/** An agent it works for or with, wherever that one runs: a tap opens its chat. */
function Mate({ topic }: { topic: Topic }) {
  const waited = useApp((s) => chat.activity(s.state, topic));
  useMinute();
  return (
    <li>
      <button type="button" className="about__mate" onClick={() => store.show({ kind: "topic", topic: topic.id })} title={`Open ${topic.title}`}>
        <TopicGlyph topic={topic} size={14} />
        <ChatPicture avatar={topic.avatar} />
        <span className="about__mate-name">{topic.master ? "Master" : topic.title}</span>
        {waited > 0 && <span className="about__mate-time num">{ago(waited)}</span>}
      </button>
    </li>
  );
}

function Mates({ topics }: { topics: Topic[] }) {
  const [all, setAll] = useState(false);
  const shown = all || topics.length <= MEMBERS + 1 ? topics : topics.slice(0, MEMBERS);
  return (
    <ul className="about__mates">
      {shown.map((t) => (
        <Mate key={t.id} topic={t} />
      ))}
      {shown.length < topics.length && (
        <li>
          <button type="button" className="about__mate about__all" onClick={() => setAll(true)}>
            Show all {topics.length}
          </button>
        </li>
      )}
    </ul>
  );
}

/** Its managers, and the agents it manages: who waits first, then who works. */
function Team({ topic, info }: { topic: string; info: Topic }) {
  const topics = useApp((s) => s.state.topics);
  const words = useRowWords(info);
  const [managers, members] = useMemo(() => {
    const team = Object.values(topics).filter((t) => t.id !== topic && managersOf({ topics }, t.id).includes(topic));
    const above = managersOf({ topics }, topic).map((id) => topics[id]);
    // The Master manages everyone: it goes unsaid beside another manager.
    const own = above.filter((t) => !t.master);
    return [own.length ? own : above, teamOrder(team)];
  }, [topics, topic]);
  if (info.master || (!managers.length && !members.length)) return null;
  return (
    <>
      {managers.length > 0 && (
        <Group title={managers.length > 1 ? "Managers" : "Manager"}>
          <Mates topics={managers} />
        </Group>
      )}
      {members.length > 0 && (
        <Group title="Team" note={words.team && <span className={`tone-${words.team.tone}`}>{words.team.text}</span>}>
          <Mates topics={members} />
        </Group>
      )}
    </>
  );
}

/** What else holds for the chat, a line each. */
function Notes({ info }: { info: Topic }) {
  useMinute();
  const { declared } = info;
  const holds = {
    muted: info.muted,
    kept: info.kept,
    ephemeral: info.ephemeral,
    deletesMs: info.start ? undefined : info.deletesMs,
    sharedBy: info.shared?.by,
    shares: info.shares?.map((to) => to.name),
    declared: declared && { paused: declared.paused, idleStopped: declared.idle_stopped, failed: declared.failed },
    reloadPending: info.reloadPending,
  };
  const notes = chatNotes(JSON.stringify(holds), Date.now());
  if (!notes.length) return null;
  return (
    <Group className="about__notes">
      <ul>
        {notes.map((note) => (
          <li key={note}>{note}</li>
        ))}
      </ul>
    </Group>
  );
}

/** What it is at, in words and since when, with what it asks, the step in hand or how long it has said nothing; of one ready or ended, when it last did something. */
function State({ topic, info }: { topic: string; info: Topic }) {
  const strip = useStrip(topic);
  const { state, team, dimmed } = useShown(info);
  const doing = useStrip(topic, { doing: true });
  const { ask } = useRowWords(info);
  const active = useApp((s) => chat.activity(s.state, info));
  useMinute();
  const words = strip?.text ?? stateLabel[state];
  // Out of reach, the strip says why it is unknown; else its reports went stale.
  const unknown = !strip && info.staleMs !== undefined ? staleFor(info.staleMs) : undefined;
  const says = info.start ? undefined : state === "unknown" ? unknown : ask ?? (info.state === "running" ? doing?.text : undefined);
  return (
    <div className={cx("about__state", dimmed && "is-dimmed")}>
      <ChatPicture avatar={info.avatar} size={32} />
      <StateGlyph state={state} team={team} size={16} />
      {info.start ? <StartStatus start={info.start} /> : <strong>{words}</strong>}
      {strip?.sinceMs ? <Since ms={strip.sinceMs} className="about__since" /> : (!strip || state === "exited") && active > 0 && <span className="about__since">last active {ago(active) === "now" ? "just now" : `${ago(active)} ago`}</span>}
      {says && says !== words && <p className="about__says">{says}</p>}
    </div>
  );
}

interface AboutProps {
  topic: string;
  info: Topic;
  provider?: string;
  away: boolean;
  /** Opens its changes, where there is room beside the chat. */
  onChanges?: () => void;
  onConfirm: (c: Confirmation) => void;
}

function About({ topic, info, provider, away, onChanges, onConfirm }: AboutProps) {
  const [job, setJob] = useState<Job>();
  return (
    <>
      <State topic={topic} info={info} />
      <Place topic={topic} info={info} away={away} onChanges={onChanges} />
      <Runs topic={topic} info={info} provider={provider} away={away} onConfirm={onConfirm} />
      {!!info.subagents?.length && (
        <Group title="Subagents" note={<span className="num">{info.subagents.length}</span>}>
          <SubagentList subagents={info.subagents} />
        </Group>
      )}
      {info.runningJobs > 0 && (
        <Group title="Background jobs" note={<span className="num">{info.runningJobs}</span>}>
          <JobList topic={topic} provider={provider} subagents={!!info.subagents?.length} opened={!!job} onOpen={setJob} />
        </Group>
      )}
      {job && <JobSheet topic={topic} job={job} onClose={() => setJob(undefined)} />}
      <Team topic={topic} info={info} />
      <Notes info={info} />
    </>
  );
}

/** Every figure of its usage; its process started again, or ended. */
function Actions({ topic, info, onUsage, onConfirm }: { topic: string; info: Topic; onUsage: () => void; onConfirm: (c: Confirmation) => void }) {
  const away = useApp((s) => outOfReach(info, s.endpoints));
  const restarting = useApp((s) => s.restarting.has(topic));
  const stopping = useApp((s) => s.stopping.has(topic));
  const forcing = useApp((s) => s.forceStopping.has(topic));
  const control = useStopControl(info.stoppingMs);
  const restarts = useMemo(() => restartOffered(info, away), [info, away]);
  const stops = info.state !== "exited" && !info.start && !away && !info.shared;
  return (
    <>
      <Button size="sm" variant="ghost" className="about__usage" onClick={onUsage}>
        Usage details
      </Button>
      {restarts && (
        <Button size="sm" busy={restarting} onClick={() => void restartAgent(topic, onConfirm)}>
          Restart
        </Button>
      )}
      {stops && (
        <Button size="sm" variant={control.phase === "force_stop" ? "danger" : "secondary"} disabled={control.phase === "stopping"} busy={control.phase === "stop" ? stopping : forcing} onClick={() => onConfirm(control.phase === "force_stop" ? forceStopConfirmation(topic) : stopConfirmation(info))}>
          {control.phase === "stop" ? stopConfirmation(info).confirm : control.label}
        </Button>
      )}
    </>
  );
}

/** Between the window and what it stands by, the least left to the app's edge, and the tallest it gets. */
const GAP = 6;
const EDGE = 12;
const TALLEST = 640;

export function AgentInfoWindow({
  name,
  under,
  over,
  onClose,
  onUsage,
  ...about
}: AboutProps & {
  name: string;
  /** The title it stands under. */
  under: RefObject<HTMLElement | null>;
  /** The composer's line, when that opened it: it stands over that, and a press there is left to it. */
  over?: RefObject<HTMLElement | null>;
  onClose: (refocus: boolean) => void;
  onUsage: () => void;
}) {
  const phone = usePhone();
  const ref = useRef<HTMLElement>(null);
  const [at, setAt] = useState<{ left: number; top?: number; bottom?: number; maxHeight: number }>();
  const { topic, info } = about;
  const place = useCallback(() => {
    // The composer's line is gone while it records: the title is always there.
    const line = over?.current;
    const by = line ?? under.current;
    if (!by) return;
    const { left, top, bottom } = by.getBoundingClientRect();
    const width = ref.current?.offsetWidth ?? 0;
    const room = (line ? top : window.innerHeight - bottom) - GAP - EDGE;
    setAt({ left: Math.max(EDGE, Math.min(left, window.innerWidth - width - EDGE)), ...(line ? { bottom: window.innerHeight - top + GAP } : { top: bottom + GAP }), maxHeight: Math.max(0, Math.min(TALLEST, room)) });
  }, [under, over]);
  useLayoutEffect(() => {
    if (phone) return;
    place();
    window.addEventListener("resize", place);
    return () => window.removeEventListener("resize", place);
  }, [phone, place]);
  // Hidden until it has its place, it can't take the focus before.
  const placed = !!at;
  useLayoutEffect(() => {
    if (placed && !phone) ref.current?.focus({ preventScroll: true });
  }, [placed, phone]);
  useEffect(() => {
    if (phone) return;
    // A menu or a dialog it opened is a part of it.
    const within = (target: EventTarget | null) => target instanceof Element && !!target.closest(".menu-layer, dialog, .toast");
    const press = (event: PointerEvent) => {
      const target = event.target as Node;
      if (!ref.current?.contains(target) && !over?.current?.contains(target) && !within(event.target)) onClose(false);
    };
    const key = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || document.querySelector(".menu-layer, dialog[open]")) return;
      // A model's name being typed takes its own Escape; a picker has none to take.
      if (event.target instanceof HTMLInputElement && isTextField(event.target)) return;
      event.preventDefault();
      event.stopPropagation();
      onClose(true);
    };
    window.addEventListener("pointerdown", press, true);
    window.addEventListener("keydown", key, true);
    return () => {
      window.removeEventListener("pointerdown", press, true);
      window.removeEventListener("keydown", key, true);
    };
  }, [phone, over, onClose]);
  const usage = () => {
    onClose(false);
    onUsage();
  };
  const actions = <Actions topic={topic} info={info} onUsage={usage} onConfirm={about.onConfirm} />;
  const body = <About {...about} />;
  if (phone)
    return (
      <Dialog title={name} onClose={() => onClose(true)} className="about-sheet" footer={actions}>
        {body}
      </Dialog>
    );
  return createPortal(
    <section ref={ref} className="about" role="dialog" aria-label={`About ${name}`} tabIndex={-1} style={at ?? { visibility: "hidden" }}>
      <div className="about__body">{body}</div>
      <footer className="about__foot">{actions}</footer>
    </section>,
    document.body,
  );
}
