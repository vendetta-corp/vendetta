// Command mode: its own screen over the whole app, like a call. The Master's
// latest reply large with its agents as live rows, its earlier replies smaller
// above, what needs the owner pinned on top, the line at the foot, and one
// agent's chat beside it (a sheet on a narrow window).
import { Headset, MessageSquareText, X } from "lucide-react";
import { useEffect, useLayoutEffect, useMemo, useRef } from "react";
import * as chat from "../kit/chatState";
import { type Message, isFinal } from "../kit/models";
import { markdownOf } from "../model/command";
import { store, useApp } from "../model/store";
import { AgentRows, useLinkedTopics } from "./AgentRow";
import { Chat } from "./Chat";
import { Button, cx } from "./common";
import { CommandSince, LineBar } from "./LineBar";
import { Markdown } from "./Markdown";
import { PriorityCards } from "./PriorityCards";

/** How many of the Master's turns the screen keeps above the latest reply. */
const EARLIER = 12;

type Turn = { id: string; from: "owner" | "master"; text: string };

/** The Master's replies and what the owner said to it, oldest first; the feed's own prompts left out. */
export function commandTurns(list: readonly Message[] | undefined): Turn[] {
  const out: Turn[] = [];
  for (const message of list ?? []) {
    if (message.from === "owner") {
      if (message.origin || !message.text.trim()) continue;
      out.push({ id: message.id, from: "owner", text: message.text });
    } else if (isFinal(message)) {
      const text = markdownOf(message);
      if (text.trim()) out.push({ id: message.id, from: "master", text });
    }
  }
  return out;
}

/** The whole screen while command mode is on. */
export function CommandScreen({ narrow }: { narrow: boolean }) {
  const master = useApp((s) => s.masterTopic);
  const on = useApp((s) => !!s.command);
  const looking = useApp((s) => s.command?.lookingAt?.topic);
  const linked = useLinkedTopics(master);
  return (
    <div className={cx("command-screen", narrow && "is-narrow", looking && !narrow && "has-column")}>
      <main className="command-screen__main" aria-label="Command" aria-busy={!on || !master}>
        <header className="command-screen__head">
          <span className="command-screen__mark" aria-hidden>
            <Headset size={16} />
          </span>
          <div className="command-screen__title">
            <h1>Command</h1>
            <p>
              Master <CommandSince />
            </p>
          </div>
          <div className="command-screen__actions">
            {master && (
              <Button size="sm" variant="ghost" icon={<MessageSquareText size={14} />} title="Leave command mode for the Master's chat" onClick={() => store.leaveCommand({ kind: "topic", topic: master })}>
                {narrow ? "Chat" : "Master's chat"}
              </Button>
            )}
            <Button size="sm" variant="secondary" icon={<X size={14} />} onClick={() => store.leaveCommand()}>
              End
            </Button>
          </div>
        </header>
        {on && master && (
          <AgentRows.Provider value={linked}>
            <PriorityCards />
            <Transcript master={master} />
          </AgentRows.Provider>
        )}
        <LineBar />
      </main>
      {looking && (
        <aside className={cx("command-column", narrow && "command-column--sheet")} aria-label="Agent">
          <Chat key={looking} topic={looking} inspector={false} command="column" />
        </aside>
      )}
    </div>
  );
}

/** The Master's turns: the latest reply large at the foot, the earlier ones smaller above it. */
function Transcript({ master }: { master: string }) {
  const list = useApp((s) => s.state.messages[chat.key(master)]);
  const turns = useMemo(() => commandTurns(list).slice(-EARLIER), [list]);
  const latest = turns.findLastIndex((t) => t.from === "master");
  const scroller = useRef<HTMLDivElement>(null);
  const last = turns.at(-1)?.id;
  // A new turn brings the foot into view, as a call's last words are.
  useLayoutEffect(() => {
    const el = scroller.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [last]);
  // Rows grow as agents report: stay at the foot while the owner has not scrolled up.
  useEffect(() => {
    const el = scroller.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    let atFoot = true;
    const onScroll = () => (atFoot = el.scrollHeight - el.scrollTop - el.clientHeight < 40);
    const watch = new ResizeObserver(() => {
      if (atFoot) el.scrollTop = el.scrollHeight;
    });
    el.addEventListener("scroll", onScroll, { passive: true });
    for (const child of el.children) watch.observe(child);
    return () => {
      el.removeEventListener("scroll", onScroll);
      watch.disconnect();
    };
  }, [turns]);
  if (!turns.length)
    return (
      <div className="command-screen__transcript" ref={scroller}>
        <p className="command-screen__empty">Say what you need. The Master answers aloud, and tells you what your agents did.</p>
      </div>
    );
  return (
    <div className="command-screen__transcript" ref={scroller} aria-live="off">
      <div className="command-screen__turns">
        {turns.map((turn, index) =>
          turn.from === "owner" ? (
            <p key={turn.id} className="command-screen__said">
              <span className="visually-hidden">You: </span>
              {turn.text}
            </p>
          ) : (
            <section key={turn.id} className={cx("command-screen__reply", index === latest ? "is-latest" : "is-earlier")} aria-label={index === latest ? "Latest reply" : "Earlier reply"}>
              <Markdown text={turn.text} />
            </section>
          ),
        )}
      </div>
    </div>
  );
}
