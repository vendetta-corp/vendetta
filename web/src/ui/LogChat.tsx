// One chat read from the message log: its messages as a chat draws them, to read only.
import { CircleHelp, Info, MessageSquareText, ShieldQuestion, Wrench } from "lucide-react";
import { Fragment, type ReactNode, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { readerZone } from "../kit/chatState";
import { type LogLine, logPlace, logTitle } from "../kit/log";
import type { Message } from "../kit/models";
import { formatMoment } from "../kit/time";
import type { LogView } from "../model/log";
import { store, useApp } from "../model/store";
import { chatMedia } from "../model/viewer";
import { ConnectionBanner } from "./Bars";
import { MessageRow, RoutineRunRow } from "./MessageRow";
import { Reader, dayLabel } from "./chat/Reader";
import { Button, Empty, PlaceLine, QuietLine, Spinner } from "./common";

const LINE_ICON: Record<LogLine["kind"], ReactNode> = {
  tools: <Wrench size={14} className="quiet-line__mark" aria-hidden />,
  question: <CircleHelp size={14} className="quiet-line__mark" aria-hidden />,
  approval: <ShieldQuestion size={14} className="quiet-line__mark" aria-hidden />,
  note: <Info size={14} className="quiet-line__mark" aria-hidden />,
};

export function LogChat({ worker, chat }: { worker: string; chat: string }) {
  const about = useApp((s) => s.log.chats?.find((c) => c.worker === worker && c.id === chat));
  const view = useApp((s) => s.log.view(worker, chat));
  const online = useApp((s) => s.isOnline);
  const live = useApp((s) => (about?.topic && s.state.topics[about.topic] ? about.topic : undefined));
  const showThinking = useApp((s) => s.thinkingShown);
  const showToolCalls = useApp((s) => s.toolCallsShown);
  const mode = useApp((s) => s.chatMode);
  const zone = readerZone();
  useEffect(() => store.log.show(worker, chat), [worker, chat]);
  const drawn = useMemo(
    () => view && store.log.draw(worker, chat, { showThinking, showToolCalls, mode }),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [view, worker, chat, showThinking, showToolCalls, mode, zone],
  );
  const gallery = useMemo(() => chatMedia(drawn?.shown ?? [], chat), [drawn, chat]);
  const lines = useMemo(() => {
    const under = new Map<string | null, LogLine[]>();
    for (const line of drawn?.lines ?? []) under.set(line.after, [...(under.get(line.after) ?? []), line]);
    return under;
  }, [drawn]);
  const [reading, setReading] = useState<Message>();
  const onRead = useCallback((m: Message) => setReading(m), []);
  const [routineOpen, setRoutineOpen] = useState<ReadonlySet<string>>(new Set());
  // Loading until the chat stands otherwise, as it does once the older ones came or were refused.
  const [askedAt, setAskedAt] = useState<LogView>();
  const loadingOlder = !!view && askedAt === view && online;
  const { scroller, column, onScroll } = useHeldScroll(drawn, view?.stand.jumped ?? 0);
  const onJump = useCallback((id: string) => scroller.current?.querySelector(`[data-message="${CSS.escape(id)}"]`)?.scrollIntoView({ block: "center" }), [scroller]);

  const stand = view?.stand;
  const title = logTitle(about);
  const nothing = !drawn?.rows.length && !drawn?.lines.length;
  const again = (
    <Button size="sm" variant="secondary" onClick={() => store.log.retry(worker, chat)}>
      Try again
    </Button>
  );
  const quiet = (after: string | null) =>
    lines.get(after)?.map((line) => (
      <div key={line.id} className="chat__item">
        <QuietLine mark={LINE_ICON[line.kind]} lead={line.lead}>
          {line.what && <span className="quiet-line__what">{line.what}</span>}
        </QuietLine>
      </div>
    ));

  return (
    <main className="chat log-chat" aria-label={title}>
      <header className="chat__head">
        <div className="chat__title">
          <div className="chat__lines">
            <div className="chat__name">
              <h1 dir="auto">{title}</h1>
            </div>
            {about && <PlaceLine parts={logPlace(about)} provider={about.harness} className="chat__place" />}
          </div>
        </div>
        <div className="chat__actions">
          {live && (
            <Button size="sm" variant="secondary" icon={<MessageSquareText size={14} />} onClick={() => store.show({ kind: "topic", topic: live })}>
              Open chat
            </Button>
          )}
        </div>
      </header>
      <ConnectionBanner />
      {stand?.as_of !== undefined && (
        <div className="banner" role="status">
          {about?.computer ?? "Its computer"} can't be reached. This is the chat as of {formatMoment(new Date(stand.as_of))}.
        </div>
      )}
      {stand?.failed && stand.read ? (
        <button type="button" className="banner banner--button" onClick={() => store.log.retry(worker, chat)}>
          The newest messages couldn't be read · tap to retry
        </button>
      ) : (
        online &&
        stand?.catching_up &&
        !nothing && (
          <div className="banner" role="status">
            <Spinner size={14} label="Catching up" /> Catching up
          </div>
        )
      )}
      {!!stand?.jumped && (
        <div className="banner" role="status">
          So much is new here that the chat moved to its newest messages.
        </div>
      )}
      <div className="chat__scroll" ref={scroller} onScroll={onScroll}>
        <div className="chat__column" ref={column}>
          {stand?.gone ? (
            <Empty title="This chat was deleted">Pick another from the list.</Empty>
          ) : stand?.failed && !stand.read ? (
            <Empty title="This chat couldn't be read" action={again} />
          ) : !stand || (!stand.read && online) ? (
            <Empty icon={<Spinner size={22} label="Loading the chat" />} title="Loading the chat" />
          ) : !stand.read ? (
            <Empty title="This chat isn't on this device">It shows once you're connected.</Empty>
          ) : (
            nothing && !stand.more && <Empty title="No messages" />
          )}
          {stand?.more && (
            <button
              type="button"
              className="btn btn--secondary btn--sm earlier"
              disabled={!online || loadingOlder}
              onClick={() => {
                setAskedAt(view);
                store.log.older(worker, chat);
              }}
            >
              {loadingOlder ? "Loading earlier messages" : "Show earlier messages"}
            </button>
          )}
          {quiet(null)}
          {drawn?.rows.map((row, index) => {
            const run = drawn.routine.get(row.id);
            const render = (message: Message, look = drawn.looks.get(message.id)) => look && <MessageRow key={message.id} message={message} look={look} gallery={gallery} onRead={onRead} onJump={onJump} />;
            return (
              // A row keeps its element as older ones come above it, which its place is held by.
              <Fragment key={row.id}>
              <div className="chat__item">
                {drawn.days[index] && (
                  <div className="day">
                    <span>{dayLabel(row.message.ts)}</span>
                  </div>
                )}
                {run ? (
                  <RoutineRunRow run={run} open={routineOpen.has(run.id)} onToggle={() => setRoutineOpen((open) => { const next = new Set(open); if (!next.delete(run.id)) next.add(run.id); return next; })}>
                    {run.messages.map((m) => render(m, run.looks.get(m.id)))}
                  </RoutineRunRow>
                ) : (
                  render(row.message)
                )}
              </div>
              {quiet(row.id)}
              </Fragment>
            );
          })}
        </div>
      </div>
      {reading && <Reader message={reading} onClose={() => setReading(undefined)} />}
    </main>
  );
}

/** How many rows from the top of the view hold the reader's place: one of them stays as older ones come. */
const HELD = 8;

/** The first rows in `column` that end below `top`: halved, as a chat can have thousands. */
function firstBelow(column: Element | null, top: number): { row: Element; end: number }[] {
  const all = column?.children;
  if (!all) return [];
  let [from, to] = [0, all.length];
  while (from < to) {
    const at = (from + to) >> 1;
    if (all[at].getBoundingClientRect().bottom > top) to = at;
    else from = at + 1;
  }
  const rows: { row: Element; end: number }[] = [];
  for (let row: Element | null = all[from] ?? null; row && rows.length < HELD; row = row.nextElementSibling)
    // Above them stands the button for earlier ones.
    if (row.classList.contains("chat__item")) rows.push({ row, end: row.getBoundingClientRect().bottom });
  return rows;
}

/** Opens at the newest message and stays there; older ones above, or new ones below, move nothing the reader looks at. A chat that `jumped` goes to the newest. */
function useHeldScroll(drawn: unknown, jumped: number) {
  const scroller = useRef<HTMLDivElement>(null);
  const column = useRef<HTMLDivElement>(null);
  const held = useRef<{ bottom: boolean; rows: { row: Element; end: number }[] }>({ bottom: true, rows: [] });
  const onScroll = useCallback(() => {
    const box = scroller.current;
    if (!box) return;
    held.current = {
      bottom: box.scrollHeight - box.scrollTop - box.clientHeight < 40,
      rows: firstBelow(column.current, box.getBoundingClientRect().top),
    };
  }, []);
  const settle = useCallback(() => {
    const box = scroller.current;
    if (!box) return;
    const { bottom, rows } = held.current;
    if (bottom) {
      box.scrollTop = box.scrollHeight;
      return;
    }
    // A line of tool calls is another one once the calls before them are here. And by its end: the
    // day above a row goes as older ones of that day come.
    const kept = rows.find(({ row }) => row.isConnected);
    if (kept) box.scrollTop += kept.row.getBoundingClientRect().bottom - kept.end;
  }, []);
  useLayoutEffect(() => {
    if (jumped) held.current = { bottom: true, rows: [] };
  }, [jumped]);
  useLayoutEffect(() => {
    settle();
    onScroll();
  }, [drawn, settle, onScroll]);
  // A picture that loads keeps the newest message in view.
  useEffect(() => {
    if (!column.current || typeof ResizeObserver === "undefined") return;
    const sizes = new ResizeObserver(() => held.current.bottom && settle());
    sizes.observe(column.current);
    return () => sizes.disconnect();
  }, [settle]);
  return { scroller, column, onScroll };
}
