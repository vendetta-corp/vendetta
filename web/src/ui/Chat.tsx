// One conversation: its messages, the bars beneath them, and the composer.
import { ArrowDown, AudioLines, Images, Info, MoreHorizontal, Search, SquareTerminal, StopCircle, Trash2, Users } from "lucide-react";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { displayName, unread } from "../kit/chatState";
import { type Message, displayed, groupingImages, images, isStatus, sameRun, stateLabel } from "../kit/models";
import { store, useApp, type Outgoing } from "../model/store";
import { ApprovalBanner, ConnectionBanner, FindBar, ListenBar, QueueBar, WorkingBar } from "./Bars";
import { Avatar, Button, type Confirmation, ConfirmDialog, Dialog, Empty, Menu, Spinner, StateDot, UnreadBadge, cx, separator, useMenu } from "./common";
import { Composer, ComposerModes, prepareFiles } from "./Composer";
import { Markdown, StyledText } from "./Markdown";
import { ChatPhotos } from "./Media";
import { MessageRow } from "./MessageRow";
import { VoicePanel, VoicePill } from "./Voice";

const PAGE = 60;

function dayLabel(ts: number): string {
  return new Intl.DateTimeFormat(undefined, { weekday: "long", day: "numeric", month: "long" }).format(new Date(ts));
}

/** A whole message, selectable, for text too long for its bubble. */
export function Reader({ message, onClose }: { message: Message; onClose: () => void }) {
  return (
    <Dialog title={message.format === "progress" ? "progress" : "message"} onClose={onClose} wide>
      <div className="reader">
        {message.format === "markdown" || message.format === "progress" ? (
          <Markdown text={message.text} dimQuotes={message.format === "progress"} />
        ) : message.format === "styled" ? (
          <p className="plain">
            <StyledText text={message.text} bold={message.bold} />
          </p>
        ) : (
          <p className="plain">{message.text}</p>
        )}
      </div>
    </Dialog>
  );
}

export function Chat({ topic, inspector }: { topic?: string; inspector: boolean }) {
  const info = useApp((s) => (topic ? s.state.topics[topic] : undefined));
  const all = useApp((s) => s.state.messages[topic ?? ""]);
  const awaitingHistory = useApp((s) => !!topic && s.awaitingHistory.has(topic));
  const name = useApp((s) => (info?.master ? "Master" : displayName(s.state, topic)));
  const project = useApp((s) => (info?.group ? s.state.groups[info.group]?.name : undefined));
  const unreadCount = useApp((s) => unread(s.state, topic));
  const hasQueue = useApp((s) => !!topic && (!!s.state.queues[topic] || !!s.state.droppedQueues[topic]));
  const voiceTopic = useApp((s) => (s.voiceMode ? s.voiceMode.topic ?? "" : null));
  const speakingHere = useApp((s) => !!s.speaker.current && s.speaker.current.topic === topic);
  const [replyTo, setReplyTo] = useState<Message>();
  const [shown, setShown] = useState(PAGE);
  const [reading, setReading] = useState<Message>();
  const [photos, setPhotos] = useState(false);
  const [queueMode, setQueueMode] = useState(false);
  const [finding, setFinding] = useState<string | null>(null);
  const [match, setMatch] = useState(0);
  const [confirm, setConfirm] = useState<Confirmation>();
  const [pending, setPending] = useState<Outgoing[]>([]);
  const [dropping, setDropping] = useState(false);
  const [atBottom, setAtBottom] = useState(true);
  const column = useRef<HTMLDivElement>(null);
  const scroller = useRef<HTMLDivElement>(null);
  const bottom = useRef(true);
  const menu = useMenu();

  const list = all ?? [];
  const start = Math.max(0, list.length - shown);
  const running = info?.state === "running";
  const expanded = useMemo(() => list.slice(start).flatMap(displayed), [list, start]);
  // A turn's working state and plan live in a bar above the composer, not in the list.
  const status = running ? [...expanded].reverse().find(isStatus) : undefined;
  const messages = useMemo(() => groupingImages(expanded.filter((m) => !isStatus(m))), [expanded]);
  const gallery = useMemo(() => list.flatMap(images), [list]);
  const byId = useMemo(() => new Map(messages.map((m) => [m.id, m])), [messages]);
  const found = useMemo(() => {
    const q = finding?.trim().toLowerCase();
    if (!q || q.length < 2) return [];
    const fold = (t: string) => t.normalize("NFD").replace(/\p{Diacritic}/gu, "").toLowerCase();
    const needle = fold(q);
    return messages.filter((m) => fold(m.text + "\n" + (m.transcript ?? "")).includes(needle)).map((m) => m.id);
  }, [finding, messages]);

  useEffect(() => {
    setReplyTo(undefined);
    setShown(PAGE);
    setFinding(null);
    setQueueMode(false);
    bottom.current = true;
    store.markRead(topic);
    store.sendPresence();
  }, [topic]);

  const scrollToBottom = useCallback((smooth = false) => {
    const el = scroller.current;
    if (el) el.scrollTo({ top: el.scrollHeight, behavior: smooth ? "smooth" : "auto" });
  }, []);

  // Open at the bottom, and follow new content while the reader is there or just sent something.
  const lastId = messages[messages.length - 1]?.id;
  const lastText = messages[messages.length - 1]?.text;
  const lastFromOwner = messages[messages.length - 1]?.from === "owner";
  useLayoutEffect(() => {
    if (bottom.current || lastFromOwner) scrollToBottom();
  }, [lastId, lastText, lastFromOwner, scrollToBottom, topic]);
  useEffect(() => {
    if (store.isViewing(topic)) store.markRead(topic);
  }, [lastId, topic]);
  // The bars beneath and late content (images, code, fonts) change heights; keep the bottom in view.
  useEffect(() => {
    const el = scroller.current;
    if (!el) return;
    const observer = new ResizeObserver(() => bottom.current && scrollToBottom());
    observer.observe(el);
    if (column.current) observer.observe(column.current);
    return () => observer.disconnect();
  }, [scrollToBottom]);
  // Opening settles over a moment; follow it while still at the bottom.
  useEffect(() => {
    const timers = [100, 350, 800].map((ms) => setTimeout(() => bottom.current && scrollToBottom(), ms));
    return () => timers.forEach(clearTimeout);
  }, [topic, scrollToBottom]);

  const jumpTo = useCallback((id: string) => {
    const el = scroller.current?.querySelector(`[data-message="${CSS.escape(id)}"]`);
    el?.scrollIntoView({ block: "center", behavior: "smooth" });
  }, []);

  useEffect(() => {
    // A new search starts at the newest match.
    setMatch(Math.max(0, found.length - 1));
    if (found.length) jumpTo(found[found.length - 1]);
  }, [found, jumpTo]);

  const onReply = useCallback((m: Message) => setReplyTo(m), []);
  const onRead = useCallback((m: Message) => setReading(m), []);
  const clearPending = useCallback(() => setPending([]), []);

  const menuItems = [
    { label: "Voice mode", icon: <AudioLines size={15} />, onSelect: () => store.startVoiceMode(topic) },
    { label: "Search in chat", icon: <Search size={15} />, onSelect: () => setFinding(""), hint: "/" },
    { label: "Photos", icon: <Images size={15} />, onSelect: () => setPhotos(true) },
    ...(topic
      ? [
          { label: "Check status", icon: <Info size={15} />, onSelect: () => store.inspect("status", topic) },
          { label: "View terminal", icon: <SquareTerminal size={15} />, onSelect: () => store.inspect("terminal", topic) },
          separator,
          {
            label: "Stop agent",
            icon: <StopCircle size={15} />,
            danger: true,
            disabled: info?.state === "exited",
            onSelect: () =>
              setConfirm({
                title: "Stop this agent?",
                message: "The agent process exits; its conversation is kept and resumes with your next prompt or from History.",
                confirm: "Stop agent",
                danger: true,
                onConfirm: () => store.send("/stop", topic),
              }),
          },
          {
            label: "Delete agent and chat",
            icon: <Trash2 size={15} />,
            danger: true,
            onSelect: () =>
              setConfirm({
                title: "Delete this agent?",
                message: "Muxscope will ask you to confirm once more before ending the agent and removing this chat.",
                confirm: "Ask to delete",
                danger: true,
                onConfirm: () => store.send("/delete", topic),
              }),
          },
        ]
      : [{ label: "Agents", icon: <Users size={15} />, onSelect: () => store.send("/agents") }]),
  ];

  useEffect(() => {
    const key = (event: KeyboardEvent) => {
      const typing = (event.target as HTMLElement).closest("input, textarea, [contenteditable]");
      if ((event.key === "f" && (event.ctrlKey || event.metaKey) && event.shiftKey) || (event.key === "/" && !typing)) {
        event.preventDefault();
        setFinding((f) => f ?? "");
      }
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, []);

  if (topic && !info) {
    return (
      <main className="chat chat--empty">
        <Empty title="This chat is gone">The agent’s chat was removed. Pick another from the list.</Empty>
      </main>
    );
  }

  const voiceHere = voiceTopic !== null && (voiceTopic || undefined) === topic;
  const voiceElsewhere = voiceTopic !== null && !voiceHere;

  return (
    <main
      className={cx("chat", dropping && "is-dropping")}
      aria-label={name}
      onDragOver={(e) => {
        if (e.dataTransfer.types.includes("Files")) {
          e.preventDefault();
          setDropping(true);
        }
      }}
      onDragLeave={(e) => {
        if (e.currentTarget === e.target) setDropping(false);
      }}
      onDrop={async (e) => {
        if (!e.dataTransfer.files.length) return;
        e.preventDefault();
        setDropping(false);
        setPending(await prepareFiles([...e.dataTransfer.files], 0));
      }}
    >
      <header className="chat__head">
        <Avatar name={name} master={info?.master} state={info?.state} size={38} />
        <div className="chat__title">
          <h1>{name}</h1>
          <p>
            {info ? (
              <>
                <StateDot state={info.state} size={8} />
                <span>{stateLabel[info.state]}</span>
                {project && <span className="chat__project">{project}</span>}
              </>
            ) : (
              <span>Muxscope commands</span>
            )}
          </p>
        </div>
        <div className="chat__actions">
          <Button variant="ghost" label="Voice mode" icon={<AudioLines size={18} />} onClick={() => store.startVoiceMode(topic)} />
          <Button variant="ghost" label="Search in chat" icon={<Search size={18} />} onClick={() => setFinding((f) => (f === null ? "" : null))} pressed={finding !== null} />
          {topic && !inspector && <Button variant="ghost" label="Check status" icon={<Info size={18} />} onClick={() => store.inspect("status", topic)} />}
          {topic && !inspector && <Button variant="ghost" label="View terminal" icon={<SquareTerminal size={18} />} onClick={() => store.inspect("terminal", topic)} />}
          <Button variant="ghost" label="More" icon={<MoreHorizontal size={18} />} onClick={menu.fromButton} />
        </div>
        {menu.at && <Menu items={menuItems} at={menu.at} onClose={menu.close} />}
      </header>
      {finding !== null && (
        <FindBar
          query={finding}
          setQuery={setFinding}
          count={found.length}
          index={match}
          move={(step) => {
            if (!found.length) return;
            const next = (match + step + found.length) % found.length;
            setMatch(next);
            jumpTo(found[next]);
          }}
          done={() => setFinding(null)}
        />
      )}
      <ConnectionBanner />
      {info?.state === "approval" && <ApprovalBanner />}
      <div
        className="chat__scroll"
        ref={scroller}
        onScroll={(e) => {
          const el = e.currentTarget;
          const near = el.scrollHeight - el.scrollTop - el.clientHeight < 80;
          bottom.current = near;
          if (near !== atBottom) setAtBottom(near);
        }}
      >
        <div className="chat__column" ref={column}>
          {start > 0 && (
            <button type="button" className="btn btn--secondary btn--sm earlier" onClick={() => setShown((n) => n + PAGE)}>
              Show earlier messages
            </button>
          )}
          {!messages.length && awaitingHistory && <Empty icon={<Spinner size={22} label="Loading history" />} title="Loading history" />}
          {!messages.length && !awaitingHistory && (
            <Empty title="No messages yet">
              {topic ? "Send a prompt to start." : "Muxscope commands go here."}
            </Empty>
          )}
          {messages.map((message, index) => {
            const previous = messages[index - 1];
            const next = messages[index + 1];
            const newDay = !previous || new Date(previous.ts).toDateString() !== new Date(message.ts).toDateString();
            return (
              <div key={message.id} className="chat__item">
                {newDay && (
                  <div className="day">
                    <span>{dayLabel(message.ts)}</span>
                  </div>
                )}
                <MessageRow
                  message={message}
                  target={message.replyTo ? byId.get(message.replyTo) : undefined}
                  latest={index === messages.length - 1}
                  running={running}
                  firstInRun={!previous || newDay || !sameRun(previous, message)}
                  lastInRun={!next || !sameRun(message, next)}
                  gallery={gallery}
                  highlighted={found[match] === message.id}
                  onReply={onReply}
                  onRead={onRead}
                  onJump={jumpTo}
                />
              </div>
            );
          })}
        </div>
      </div>
      {!atBottom && (
        <button
          type="button"
          className="jump"
          onClick={() => {
            bottom.current = true;
            scrollToBottom(true);
          }}
          aria-label="Jump to latest"
          title="Jump to latest"
        >
          <ArrowDown size={18} />
          <UnreadBadge count={unreadCount} />
        </button>
      )}
      <div className="chat__bottom">
        {voiceElsewhere && <VoicePill />}
        {speakingHere && !voiceHere && <ListenBar />}
        {topic && hasQueue && <QueueBar topic={topic} />}
        {running && <WorkingBar status={status} accessory={!voiceHere ? <ComposerModes topic={topic} queueMode={queueMode} setQueueMode={setQueueMode} compact /> : undefined} />}
        {voiceHere ? (
          <VoicePanel />
        ) : (
          <Composer
            topic={topic}
            replyTo={replyTo}
            setReplyTo={setReplyTo}
            queueMode={queueMode}
            setQueueMode={setQueueMode}
            showsModes={!running}
            pending={pending}
            clearPending={clearPending}
          />
        )}
      </div>
      {dropping && <div className="drop-hint">Drop files to attach</div>}
      {reading && <Reader message={reading} onClose={() => setReading(undefined)} />}
      {photos && <ChatPhotos images={gallery} onClose={() => setPhotos(false)} />}
      {confirm && <ConfirmDialog confirmation={confirm} onClose={() => setConfirm(undefined)} />}
    </main>
  );
}
