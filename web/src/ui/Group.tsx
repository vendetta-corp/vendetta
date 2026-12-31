// A group chat's own parts: who wrote a message, the lines and cards under one that asks its agents, what the group is
// at, and the sheet that shows and changes who is in it. What each says and offers is the kit's (kit/group.ts).
import { ChevronUp, Clock, LogOut, MoreHorizontal, Pencil, Search, Square, User, UserMinus, UserPlus } from "lucide-react";
import { useCallback, useEffect, useMemo, useState } from "react";
import * as chat from "../kit/chatState";
import { type AskLine, GROUP_WORDS, type GroupView, type Joins, type MemberRow, type PersonRow, type Writer, addingPerson, groupView, invites, joinable } from "../kit/group";
import type { AgentState, Topic } from "../kit/models";
import { groupTitle } from "../kit/sharing";
import type { GroupInvite, GroupPeople } from "../kit/wire";
import { awayHosts, openCards } from "../model/priority";
import { store, useApp } from "../model/store";
import { Asking, Waiting } from "./AskCard";
import { Button, ChatPicture, type Confirmation, ConfirmDialog, Dialog, Menu, type MenuItem, Segmented, Spinner, StateGlyph, TopicGlyph, cx, useMenu } from "./common";
import { leaveConfirmation } from "./chatActions";
import { useMinute } from "./minute";
import { AgentPick } from "./picks";
import { finePointer } from "./viewport";

const hrefOf = (topic: string) => `#/topic/${encodeURIComponent(topic)}`;

/** The group `topic` is, as it stands now; none for another chat. */
export function useGroup(topic: string | undefined): GroupView | undefined {
  const group = useApp((s) => (topic ? s.state.topics[topic]?.groupChat : undefined));
  // A usage limit says when it ends.
  const minute = useMinute();
  // eslint-disable-next-line react-hooks/exhaustive-deps
  return useMemo(() => (topic && group ? groupView(store.state, topic, Date.now()) : undefined), [topic, group, minute]);
}

/** Who wrote a message, over the first of a run of theirs; it opens their own chat. */
export function WriterLine({ writer }: { writer: Writer }) {
  const avatar = useApp((s) => (writer.topic ? s.state.topics[writer.topic]?.avatar : undefined));
  const named = (
    <>
      <ChatPicture avatar={avatar} size={16} />
      <span className="writer__name">{writer.name}</span>
    </>
  );
  return writer.topic ? (
    <a className="writer" href={hrefOf(writer.topic)} title={`Open ${writer.name}'s own chat`}>
      {named}
    </a>
  ) : (
    <span className="writer">{named}</span>
  );
}

/** What one agent asks the owner in its own chat, answered here too. */
function MemberCard({ topic }: { topic: string }) {
  const own = useApp((s) => s.state.topics[topic]);
  const messages = useApp((s) => s.state.messages[topic]);
  const away = useApp((s) => awayHosts(s.state, s.endpoints));
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const cards = useMemo(() => openCards(store.state, away).filter((card) => card.topic === topic).sort((a, b) => a.ts - b.ts), [own, messages, away, topic]);
  return <div className="ask-line__card">{cards.length ? cards.map((card) => <Asking key={card.message} card={card} />) : <Waiting topic={topic} />}</div>;
}

function AskRow({ topic, ask }: { topic: string; ask: AskLine }) {
  const [busy, setBusy] = useState(false);
  const act = async (action: "group_ask_again" | "group_cancel_ask") => {
    setBusy(true);
    await store.changeGroup(action, { topic, row: ask.row, no: ask.member });
    setBusy(false);
  };
  return (
    <li className="ask-line">
      <div className="ask-line__says">
        <span className="ask-line__words">{ask.words}</span>
        {ask.title && (
          <Button size="sm" variant={ask.action === "letAnswer" ? "secondary" : "ghost"} disabled={busy} label={`${ask.title}: ${ask.name}`} onClick={() => void act("group_ask_again")}>
            {ask.title}
          </Button>
        )}
        {ask.cancels && (
          <Button size="sm" variant="ghost" disabled={busy} label={`Cancel: ${ask.name}`} onClick={() => void act("group_cancel_ask")}>
            Cancel
          </Button>
        )}
      </div>
      {ask.card && <MemberCard topic={ask.card} />}
    </li>
  );
}

/** Under a message, how it stands with each agent it asks that has not answered. */
export function AskLines({ topic, asks }: { topic: string; asks: AskLine[] }) {
  if (!asks.length) return null;
  return (
    <ul className="chat__item ask-lines">
      {asks.map((ask) => (
        <AskRow key={ask.member} topic={topic} ask={ask} />
      ))}
    </ul>
  );
}

/** What the group is at, on the message box; it opens the group's agents. */
export function GroupStrip({ view, state, onOpen }: { view: GroupView; state: AgentState; onOpen: () => void }) {
  if (!view.says) return null;
  return (
    <button type="button" className="strip" aria-haspopup="dialog" onClick={onOpen}>
      <span className="strip__icon" aria-hidden>
        {state === "idle" ? <Clock size={14} /> : <StateGlyph state={state} size={14} />}
      </span>
      <span className="strip__text" title={view.says}>
        {view.says}
      </span>
      <span className="strip__facts">
        <ChevronUp size={14} className="strip__chevron" aria-hidden />
      </span>
    </button>
  );
}

/** Agents to pick from, those that can't join greyed with the reason. `picked` shows which are in already. */
export function AgentPicker({ joins, picked, busy, onPick }: { joins: Joins[]; picked?: readonly string[]; busy?: string; onPick: (topic: string) => void }) {
  const topics = useApp((s) => s.state.topics);
  const groups = useApp((s) => s.state.groups);
  const [query, setQuery] = useState("");
  const q = query.trim().toLowerCase();
  const says = (topic: Topic) => {
    const project = topic.group ? groups[topic.group] : undefined;
    return `${chat.displayName({ topics }, topic.id)}\n${project ? groupTitle(project) : ""}`.toLowerCase();
  };
  const shown = joins.filter((it) => topics[it.topic] && (!q || says(topics[it.topic]).includes(q)));
  return (
    <>
      <span className="search">
        <Search size={15} aria-hidden />
        <input value={query} onChange={(e) => setQuery(e.target.value)} onKeyDown={(e) => e.key === "Enter" && e.preventDefault()} placeholder="Find an agent" aria-label="Find an agent" autoFocus={!picked && finePointer()} />
      </span>
      {!shown.length && <p className="project-picker__none">{joins.length ? "No agent matches." : "There is no agent to add."}</p>}
      <div className="rows group-picker" role="list" aria-label="Agents to pick from">
        {shown.map(({ topic, why }) => {
          const chosen = picked?.includes(topic) ?? false;
          return (
            <div role="listitem" key={topic}>
              <button type="button" className={cx("item project-option", chosen && "is-chosen")} aria-pressed={picked ? chosen : undefined} disabled={!!why || !!busy} onClick={() => onPick(topic)}>
                <AgentPick topic={topics[topic]} title={chat.displayName({ topics }, topic)} className="project-option__title" says={why && <span className="item__sub is-prose">{why}</span>} />
                {busy === topic && <Spinner label="Adding" />}
              </button>
            </div>
          );
        })}
      </div>
    </>
  );
}

/** Adds one agent to the group at a tap. */
function AddAgent({ topic, onClose }: { topic: string; onClose: () => void }) {
  const topics = useApp((s) => s.state.topics);
  const harnesses = useApp((s) => s.harnesses);
  const [busy, setBusy] = useState<string>();
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const joins = useMemo(() => joinable(store.state, topic, [], harnesses), [topics, topic, harnesses]);
  const add = async (agent: string) => {
    setBusy(agent);
    const outcome = await store.changeGroup("group_add", { topic, agent });
    setBusy(undefined);
    if (outcome.kind === "done") onClose();
  };
  return (
    <Dialog title="Add agent" className="dialog--picker" onClose={onClose}>
      <p className="dialog__lead">{GROUP_WORDS.adding}</p>
      <AgentPicker joins={joins} busy={busy} onPick={(agent) => void add(agent)} />
    </Dialog>
  );
}

/** Adds one person at a tap on Add, once it says what they get to read and to ask. */
function AddPerson({ topic, onClose }: { topic: string; onClose: () => void }) {
  const group = useApp((s) => s.state.topics[topic]?.groupChat);
  const online = useApp((s) => s.link.kind === "online");
  const [people, setPeople] = useState<GroupInvite[]>();
  const [failed, setFailed] = useState<string>();
  const [picked, setPicked] = useState<string>();
  const [reads, setReads] = useState<"now" | "all">("now");
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    if (!online) return;
    let live = true;
    void store.call("agents", "group_people", { topic }).then((outcome) => {
      if (!live) return;
      setFailed(outcome.kind === "done" ? undefined : outcome.message);
      if (outcome.kind === "done") setPeople((outcome.value as GroupPeople | undefined)?.people ?? []);
    });
    return () => void (live = false);
  }, [topic, online]);
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const rows = useMemo(() => people && invites(store.state, topic, people), [people, group, topic]);
  const chosen = rows?.find((row) => row.person === picked && !row.why);
  const add = async () => {
    if (!chosen) return;
    setBusy(true);
    const outcome = await store.changeGroup("group_add_person", { topic, person: chosen.person, ...(reads === "all" ? { all: true } : {}) });
    setBusy(false);
    if (outcome.kind === "done") onClose();
  };
  return (
    <Dialog
      title="Add person"
      className="dialog--picker"
      onClose={onClose}
      footer={
        <Button variant="primary" busy={busy} disabled={!chosen || !online} onClick={() => void add()}>
          Add
        </Button>
      }
    >
      {failed && (
        <p className="dialog__lead" role="alert">
          {failed}
        </p>
      )}
      {!rows && !failed && <Spinner label="Reading who there is" />}
      {rows?.length === 0 && <p className="project-picker__none">{GROUP_WORDS.noPeople}</p>}
      <div className="rows group-picker" role="list" aria-label="People to pick from">
        {rows?.map((row) => (
          <div role="listitem" key={row.person}>
            <button type="button" className={cx("item project-option", row === chosen && "is-chosen")} aria-pressed={row === chosen} disabled={!!row.why || busy} onClick={() => setPicked(row.person)}>
              <span className="item__lead">
                <User size={16} aria-hidden />
              </span>
              <span className="item__body">
                <span className="item__title">{row.name}</span>
                {row.why && <span className="item__sub is-prose">{row.why}</span>}
              </span>
            </button>
          </div>
        ))}
      </div>
      {chosen && (
        <>
          <Segmented label={`What ${chosen.name} can read`} value={reads} onChange={setReads} disabled={busy} options={[{ value: "now", label: GROUP_WORDS.fromNow }, { value: "all", label: GROUP_WORDS.all }]} />
          <p className="dialog__lead">{addingPerson(store.state, topic, chosen.name, reads === "all")}</p>
        </>
      )}
    </Dialog>
  );
}

/** What the owner changes about who is in the group; `after` is what taking them out leaves. */
const changing = (topic: string, { no, name }: { no: number; name: string }, after: string, onConfirm: (c: Confirmation) => void): MenuItem[] => [
  {
    label: "Rename…",
    icon: <Pencil size={15} />,
    onSelect: () =>
      onConfirm({
        title: `Rename ${name}`,
        message: "Only this group calls it so.",
        confirm: "Save",
        field: { label: "Name", value: name, needed: true },
        onConfirm: (to) => void store.changeGroup("group_rename_member", { topic, no, name: to.trim() }),
      }),
  },
  {
    label: "Remove from group",
    icon: <UserMinus size={15} />,
    danger: true,
    onSelect: () => onConfirm({ title: `Remove ${name}?`, message: after, confirm: "Remove", danger: true, onConfirm: () => void store.changeGroup("group_remove", { topic, no }) }),
  },
];

/** A person of the group, the owner among them for the others. */
function Person({ topic, person, changes, onConfirm }: { topic: string; person: PersonRow; changes: boolean; onConfirm: (c: Confirmation) => void }) {
  const menu = useMenu();
  const [row, setRow] = useState<HTMLLIElement | null>(null);
  return (
    <li ref={setRow} className="item">
      <span className="item__lead">
        <User size={16} aria-label="Person" />
      </span>
      <span className="item__body">
        <span className="item__title">{person.name}</span>
        {person.words && <span className="item__sub is-prose">{person.words}</span>}
      </span>
      {changes && (
        <span className="item__control">
          <Button size="sm" variant="ghost" icon={<MoreHorizontal size={16} />} label={`More for ${person.name}`} onClick={menu.fromButton} />
        </span>
      )}
      {menu.at && <Menu at={menu.at} within={row?.closest("dialog")} title={person.name} items={changing(topic, person, "They can no longer read this group. What they wrote stays here.", onConfirm)} onClose={menu.close} />}
    </li>
  );
}

function Member({ topic, member, changes, onConfirm }: { topic: string; member: MemberRow; changes: boolean; onConfirm: (c: Confirmation) => void }) {
  const own = useApp((s) => (member.topic ? s.state.topics[member.topic] : undefined));
  /** Another keeps the group: their agents' chats are not told of here. */
  const guest = useApp((s) => !!s.state.topics[topic]?.groupChat?.you);
  const title = useApp((s) => (member.topic && s.state.topics[member.topic] ? chat.displayName(s.state, member.topic) : undefined));
  const [stopping, setStopping] = useState(false);
  const menu = useMenu();
  const [row, setRow] = useState<HTMLLIElement | null>(null);
  const stop = async () => {
    setStopping(true);
    await store.changeGroup("interrupt", { topic, no: member.no });
    setStopping(false);
  };
  const items = changing(topic, member, "What it wrote stays here, and it keeps its own chat.", onConfirm);
  // What it is at for the group, else which chat goes by another name here.
  const says = member.words || (title && title !== member.name ? title : !own && !guest ? "Its chat is gone" : undefined);
  return (
    <li ref={setRow} className="item">
      <span className="item__lead">{own && <TopicGlyph topic={own} />}</span>
      <span className="item__body">
        <span className="item__line item__line--agent">
          <ChatPicture avatar={own?.avatar} />
          {member.topic && own ? (
            <a className="item__title" href={hrefOf(member.topic)} title={`Open ${member.name}'s own chat`}>
              {member.name}
            </a>
          ) : (
            <span className="item__title">{member.name}</span>
          )}
        </span>
        {says && <span className="item__sub is-prose">{says}</span>}
      </span>
      {member.stops && (
        <span className="item__control">
          <Button size="sm" disabled={stopping} onClick={() => void stop()} label={`Stop ${member.name}`}>
            Stop
          </Button>
        </span>
      )}
      {changes && (
        <span className="item__control">
          <Button size="sm" variant="ghost" icon={<MoreHorizontal size={16} />} label={`More for ${member.name}`} onClick={menu.fromButton} />
        </span>
      )}
      {menu.at && <Menu at={menu.at} within={row?.closest("dialog")} title={member.name} items={items} onClose={menu.close} />}
    </li>
  );
}

/** Who is in the group: what each agent is at, Stop for one or all, and for the owner adding, naming and taking out; another may leave. */
export function GroupSheet({ topic, view, onClose }: { topic: string; view: GroupView; onClose: () => void }) {
  const [adding, setAdding] = useState<"agent" | "person">();
  const [confirm, setConfirm] = useState<Confirmation>();
  const interrupting = useApp((s) => s.interrupting.has(topic));
  const works = !view.note;
  const added = useCallback(() => setAdding(undefined), []);
  return (
    <Dialog
      title={GROUP_WORDS.agents}
      className="dialog--picker group-sheet"
      onClose={onClose}
      footer={
        works && (
          <>
            {view.stops && (
              <Button icon={<Square size={14} />} disabled={interrupting} onClick={() => void store.interruptAgent(topic)}>
                Stop all
              </Button>
            )}
            {view.leaves && (
              <Button icon={<LogOut size={14} />} onClick={() => setConfirm(leaveConfirmation(topic))}>
                Leave group
              </Button>
            )}
            {view.changes && (
              <>
                <Button icon={<UserPlus size={15} />} disabled={!!view.fullOfPeople} onClick={() => setAdding("person")}>
                  Add person
                </Button>
                <Button variant="primary" icon={<UserPlus size={15} />} disabled={!!view.full} onClick={() => setAdding("agent")}>
                  Add agent
                </Button>
              </>
            )}
          </>
        )
      }
    >
      {view.note && <p className="dialog__lead">{view.note}</p>}
      {!view.members.length && <p className="project-picker__none">No agent is in this group.</p>}
      <ul className="rows" aria-label={GROUP_WORDS.agents}>
        {view.members.map((member) => (
          <Member key={member.no} topic={topic} member={member} changes={view.changes} onConfirm={setConfirm} />
        ))}
        {view.people.map((person) => (
          <Person key={`person-${person.no}`} topic={topic} person={person} changes={view.changes} onConfirm={setConfirm} />
        ))}
      </ul>
      {view.changes && [view.full, view.fullOfPeople].map((why) => why && <p key={why} className="dialog__lead">{why}.</p>)}
      {adding === "agent" && <AddAgent topic={topic} onClose={added} />}
      {adding === "person" && <AddPerson topic={topic} onClose={added} />}
      {confirm && <ConfirmDialog confirmation={confirm} onClose={() => setConfirm(undefined)} />}
    </Dialog>
  );
}
