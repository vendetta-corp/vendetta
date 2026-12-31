// The menu @ opens above the message box: a group's agents, a shared chat's people and the message's photos, then chats and tasks
// under a bar of projects. The kit orders and narrows it (kit/mentions.ts).
import { ChevronRight, ListChecks, User } from "lucide-react";
import { memo, useEffect, useMemo, useRef, useState } from "react";
import type { MemberRow } from "../../kit/group";
import { rowRight } from "../../kit/lists";
import { ALL_PROJECTS, type Mention, type MentionChat, type MentionMenu, agentMention, mentionMenu, personMention, memberMention, photoMention, photoNumbers, taskMention } from "../../kit/mentions";
import { mentionMarks } from "../../kit/rust";
import type { NotePerson } from "../../kit/wire";
import { type Outgoing, store, useApp } from "../../model/store";
import { ChatPicture, ProviderIcon, Spinner, TopicGlyph, cx } from "../common";
import { useMinute } from "../minute";
import { HintChip, useHintsAllowed } from "../shortcuts";
import { usePhotoUrls } from "./attachments";

/** A row: what picking it names, or the chats it opens. */
type Row = { key: string } & (
  | { mention: Mention; chat?: MentionChat; detail?: string }
  | { mention?: undefined; opens: "older" | "elsewhere"; count: number }
);

export interface Mentions extends Pick<MentionMenu, "projects" | "chosen"> {
  term: string;
  rows: Row[];
  /** The highlighted row. */
  active: number;
  highlight: (row: number) => void;
  /** Shows a project's chats, or every project's. */
  choose: (project: string) => void;
  /** Picks a row: names it in the message, or opens what it counts. */
  take: (row: number) => void;
}

/** Where the bar starts: the open chat's project, its older chats behind their row. */
const START: { chosen?: string; older: boolean } = { older: false };

/** What `term` after the @ lists, kept current while it shows; none without one, or past a sentence that names nothing. */
export function useMentions(topic: string | undefined, term: string | undefined, attachments: Outgoing[], people: NotePerson[], members: MemberRow[] | undefined, pick: (mention: Mention) => void): Mentions | undefined {
  const open = term !== undefined;
  const view = useApp((s) => (open ? s.view : undefined));
  const history = useApp((s) => (open ? s.history : undefined));
  const tasks = useApp((s) => (open ? s.tasks : undefined));
  const workers = useApp((s) => (open ? s.workerList : undefined));
  const harnesses = useApp((s) => (open ? s.harnesses : undefined));
  const [at, setAt] = useState(START);
  useEffect(() => {
    if (!open) setAt(START);
  }, [open]);
  const all = useMemo(() => (open ? store.mentionable(topic && members ? { topic, members } : undefined) : undefined), [open, topic, members, view, history, tasks, workers, harnesses]);
  const shown = useMemo(() => {
    if (!all || term === undefined) return undefined;
    const first = [...(members ?? []).map(memberMention), ...people.map(personMention), ...photoNumbers(attachments).map(photoMention)];
    const menu = mentionMenu({ ...all, first: first.map((m) => m.name), open: topic, ...at, term, nowMs: Date.now() });
    const rows = menu.rows.map((row): Row => {
      if ("count" in row) return { key: row.kind, opens: row.kind, count: row.count };
      if (row.kind === "chat") {
        const chat = all.chats[row.index];
        return { key: `agent:${chat.topic}`, mention: agentMention(chat.topic, chat.title), chat };
      }
      const task = row.kind === "task" ? all.tasks[row.index] : undefined;
      const mention = task ? taskMention(task) : first[row.index];
      return { key: `${mention.kind}:${mention.id}`, mention, detail: task ? task.project : mention.kind === "person" ? "Person" : mention.kind === "member" ? "In this group" : undefined };
    });
    return { ...menu, rows };
  }, [all, term, topic, people, members, attachments, at]);
  const rows = shown?.rows ?? [];
  const [active, highlight] = useHighlight(rows, `${shown?.chosen}\n${term}`);
  if (!shown || shown.over || term === undefined) return undefined;
  const choose = (chosen: string) => setAt({ chosen, older: false });
  const take = (index: number) => {
    const row = rows[index];
    if (row.mention) pick(row.mention);
    else if (row.opens === "older") setAt({ ...at, older: true });
    else choose(ALL_PROJECTS);
  };
  return { projects: shown.projects, chosen: shown.chosen, rows, term, active, highlight, choose, take };
}

/**
 * The highlighted row, and what moves it. It is the first until the owner moves it; then it stays on
 * what they moved it to, wherever its row goes, or on the nearest row once that one is gone. Another
 * word or project starts from its first row.
 */
function useHighlight(rows: Row[], list: string): [number, (row: number) => void] {
  const [marked, setMarked] = useState<{ list: string; key: string; row: number }>();
  const held = marked?.list === list ? marked : undefined;
  const found = held ? rows.findIndex((row) => row.key === held.key) : 0;
  const active = found >= 0 ? found : Math.max(0, Math.min(held!.row, rows.length - 1));
  const mark = (row: number) => setMarked({ list, key: rows[row].key, row });
  useEffect(() => {
    if (marked && !held) setMarked(undefined);
    else if (held && rows.length && (found < 0 || held.row !== active)) mark(active);
  });
  return [active, mark];
}

/** The bar shows once there is more than one project to choose. */
export const hasBar = (menu: Mentions) => menu.projects.length > 2;

/** The next project of the bar, for Tab: round to All after the last. */
export function nextProject({ projects, chosen }: Mentions): string {
  return projects[(projects.findIndex((project) => project.id === chosen) + 1) % projects.length].id;
}

/** `text` with the typed words marked. */
function Marked({ text, term }: { text: string; term: string }) {
  const marks = term && text ? mentionMarks(text, term) : [];
  if (!marks.length) return text;
  const parts = [];
  let from = 0;
  for (let i = 0; i < marks.length; i += 2) {
    parts.push(text.slice(from, marks[i]), <mark key={i}>{text.slice(marks[i], marks[i + 1])}</mark>);
    from = marks[i + 1];
  }
  return [...parts, text.slice(from)];
}

/** A chat: its state, title and age, then its harness, computer, project and manager. As plain facts, so an unchanged row isn't drawn again. */
const ChatRow = memo(function ChatRow({ topic, title, projectTitle, computer, manager, harness, state, activeMs, term, named }: Omit<MentionChat, "project"> & { term: string; /** Its project is said: the bar shows more than one's. */ named: boolean }) {
  const shown = useApp((s) => s.view.topics[topic]);
  const provider = useApp((s) => shown?.provider ?? s.history?.find((entry) => entry.topic === topic)?.provider);
  const minute = useMinute();
  const age = useMemo(() => rowRight(activeMs, Date.now(), undefined).waited, [activeMs, minute]);
  const place = [computer, named ? projectTitle : ""].filter(Boolean).join(" · ");
  return (
    <>
      <span className="mention__icon">{shown && <TopicGlyph topic={shown} />}</span>
      <span className="mention__name">
        <Marked text={title} term={term} />
      </span>
      <span className="mention__place">
        {provider && <ProviderIcon provider={provider} size={13} />}
        {/* Its logo stands for its name, which shows when the name is what was typed. */}
        {!!term && mentionMarks(harness, term).length > 0 && (
          <span>
            <Marked text={harness} term={term} />
          </span>
        )}
        <span className="mention__where">
          <Marked text={place} term={term} />
          {manager && (
            <>
              {place && " · "}under <Marked text={manager} term={term} />
            </>
          )}
        </span>
      </span>
      {age && <span className="mention__age num">{state === "exited" ? `ended ${age}` : age}</span>}
    </>
  );
});

function MemberIcon({ topic }: { topic: string }) {
  const own = useApp((s) => s.view.topics[topic]);
  return <span className="mention__icon">{own?.avatar ? <ChatPicture avatar={own.avatar} size={16} /> : own && <TopicGlyph topic={own} />}</span>;
}

/** The menu: its rows, then the bar of projects, beside the message box whatever the rows come to. */
export function MentionPicker({ menu, attachments }: { menu: Mentions; attachments: Outgoing[] }) {
  const { term, rows, active, projects, chosen } = menu;
  const personalHub = useApp((s) => s.state.personalHub);
  useEffect(() => {
    // Chats' conversation keys come from history; tasks from the hub.
    if (!store.history) store.refreshHistory();
    if (!store.tasks && !store.tasksLoading && personalHub) store.refreshTasks();
  }, [personalHub]);
  const urls = usePhotoUrls(attachments);
  const keys = useHintsAllowed();
  const list = useRef<HTMLUListElement>(null);
  const bar = useRef<HTMLDivElement>(null);
  // Another word or project lists from its first row, wherever the last list was scrolled.
  useEffect(() => {
    if (list.current) list.current.scrollTop = 0;
  }, [term, chosen]);
  useEffect(() => {
    list.current?.querySelector(".is-active")?.scrollIntoView({ block: "nearest" });
  }, [active]);
  useEffect(() => {
    bar.current?.querySelector("[aria-pressed=true]")?.scrollIntoView({ block: "nearest", inline: "nearest" });
  }, [chosen]);
  // Tasks and providers are still on their way: nothing reads as missing yet.
  const loading = useApp((s) => s.historyLoading || s.tasksLoading);
  return (
    // A press leaves the caret in the message.
    <div className="mentions" onPointerDown={(e) => e.preventDefault()}>
      {rows.length > 0 ? (
        <ul className="mentions__list" role="listbox" aria-label="Mention" id="mention-list" ref={list}>
          {rows.map((row, i) => (
            <li
              key={row.key}
              id={`mention-${i}`}
              role="option"
              aria-selected={i === active}
              className={cx("mention", i === active && "is-active", row.mention && row.chat?.state === "exited" && "is-over", !row.mention && "mention--more")}
              // Only the pointer moving moves it, not a row arriving beneath a still one.
              onPointerMove={() => i !== active && menu.highlight(i)}
              onClick={() => menu.take(i)}
            >
              {!row.mention ? (
                <>
                  <ChevronRight size={16} className="mention__icon" aria-hidden />
                  <span>{row.opens === "older" ? `${row.count} older and ended` : `${row.count} more in All`}</span>
                </>
              ) : row.chat ? (
                <ChatRow {...row.chat} term={term} named={chosen === ALL_PROJECTS} />
              ) : (
                <>
                  {row.mention.kind === "member" ? (
                    <MemberIcon topic={row.mention.id} />
                  ) : row.mention.kind === "person" ? (
                    <User size={16} className="mention__icon" aria-hidden />
                  ) : row.mention.kind === "task" ? (
                    <ListChecks size={16} className="mention__icon" aria-hidden />
                  ) : urls[Number(row.mention.id) - 1] ? (
                    <img src={urls[Number(row.mention.id) - 1]} alt="" className="mention__thumb" />
                  ) : (
                    <span className="mention__thumb" aria-hidden />
                  )}
                  <span className="mention__name">
                    <Marked text={row.mention.name} term={term} />
                  </span>
                  {row.detail && (
                    <span className="mention__place">
                      <Marked text={row.detail} term={row.mention.kind === "task" ? term : ""} />
                    </span>
                  )}
                </>
              )}
            </li>
          ))}
        </ul>
      ) : loading ? (
        <p className="mentions__none muted small">
          <Spinner size={13} label="Loading mentions" /> Loading
        </p>
      ) : (
        <p className="mentions__none muted small">{term ? "No chat matches." : "No chats or tasks to mention"}</p>
      )}
      {hasBar(menu) && (
        <div className="mentions__bar">
          <div className="mentions__projects" role="group" aria-label="Projects" ref={bar}>
            {projects.map(({ id, title }) => (
              <button key={id} type="button" tabIndex={-1} className="mentions__project" aria-pressed={id === chosen} onClick={() => menu.choose(id)}>
                {title}
              </button>
            ))}
          </div>
          {keys && <HintChip keys="Tab" />}
        </div>
      )}
    </div>
  );
}
