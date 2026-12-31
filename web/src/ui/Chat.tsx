// One conversation: its messages, the bars beneath them, and the composer.
import { ArrowDown, ArrowRightLeft, Server, Trash2 } from "lucide-react";
import { Fragment, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { canMoveChat, currentComputer, moveBanner } from "../kit/chatMove";
import * as chat from "../kit/chatState";
import { displayName, unread } from "../kit/chatState";
import { type DeletionNote, type Message, type Pin, rowMessages, sandboxDown, stateLabel, unreachableWorker } from "../kit/models";
import { terminalApproval } from "../kit/approval";
import { isResolvedMenu, showsButtons } from "../kit/question";
import { type RowFacts, outOfReach, rowLook } from "../kit/rowLook";
import { sandboxDownNote } from "../kit/connect";
import { kept } from "../kit/kept";
import { fileKey } from "../kit/projectFiles";
import { type ChatAction as ShareAction, allows, groupTitle, inputBlocked } from "../kit/sharing";
import type * as Wire from "../kit/wire";
import { type Outgoing, store, useApp, voiceModeOn } from "../model/store";
import { type ViewerItem, chatMedia } from "../model/viewer";
import { ConnectionBanner, FindBar, ListenBar } from "./Bars";
import { ChatPictureDialog } from "./ChatPicture";
import { Composer, prepareFiles } from "./Composer";
import { ChatPhotos } from "./Media";
import { MessageRow, RoutineRunRow } from "./MessageRow";
import { NewChat } from "./NewChat";
import { PageViewer } from "./Pages";
import { PinnedStrip } from "./Pins";
import { useStartView } from "./Start";
import { TeamChoicesDialog } from "./TeamChoices";
import { UsageDialog } from "./Usage";
import { VoicePanel, VoicePill } from "./Voice";
import { SharedInputLine } from "./Sharing";
import { chatTarget, deleteConfirmation } from "./chatActions";
import { Button, type Confirmation, ConfirmDialog, Empty, Spinner, UnreadBadge, cx, useShown } from "./common";
import { AskLines, GroupSheet, GroupStrip, useGroup } from "./Group";
import { SnoozeDialog } from "./lifecycle";
import { OPENING_TEXT, filling } from "./opening";
import { usePullUpToRefresh } from "./touch";
import { AgentInfoWindow } from "./chat/AgentInfo";
import { ChatHeader } from "./chat/ChatHeader";
import { MessageBox } from "./chat/MessageBox";
import { useChatBarMenu } from "./chat/chatBarMenu";
import { HoldPlace } from "./chat/holdPlace";
import { LogLines, LogNotices, linesUnder } from "./chat/LogLines";
import { HistoryLacks, InterruptedMark, Reader, dayLabel } from "./chat/Reader";
import { PAGE, useChatScroll } from "./chat/useChatScroll";
import { useLogged } from "./chat/useLogged";

export { Reader };

/**
 * `command`: an agent's chat beside the command screen, with a way to close.
 * `beside`: a chat beside a page, with Open chat and, with `onClose`, a way to hide it.
 */
export function Chat({ topic, inspector, inspectorRoom = inspector, command, beside }: { topic?: string; inspector: boolean; inspectorRoom?: boolean; command?: "column"; beside?: { onClose?: () => void } }) {
  const state = useApp((s) => s.view);
  const info = topic ? state.topics[topic] : undefined;
  // A chat Create replied with that has not arrived yet starts as one.
  const awaited = useApp((s) => !!topic && !info && s.opening.has(topic));
  const opened = useMemo((): Wire.Start => ({ phase: "launching", since_ms: Date.now() }), [topic, awaited]);
  const opening = useStartView(awaited ? opened : undefined);
  const all = useApp((s) => s.state.messages[topic ?? ""]);
  const logged = useLogged(topic);
  const synced = useApp((s) => !!s.state.epoch);
  const elsewhere = useApp((s) => s.endpoints?.elsewhereNote());
  // After a switch of endpoints, the open chat waits for the new one to name it.
  const awaitingHistory = useApp((s) => !!topic && s.awaitingHistory.has(topic));
  const starting = useApp((s) => {
    const declared = topic ? s.state.topics[topic]?.declared : undefined;
    return !!declared && s.fileBusy.has(`${fileKey(declared)} agent:${declared.id}`);
  });
  // What is on its way, as the kit marks it in a header; a Stop the agent outlived reads as stopping too, until it exits.
  const busyFacts = useApp((s) => {
    const t = topic ? s.state.topics[topic] : undefined;
    if (!topic || !t) return "";
    const flags = {
      deleting: s.deleting.has(topic),
      stopping: s.stopping.has(topic) || t.stoppingMs !== undefined,
      force_stopping: s.forceStopping.has(topic),
      restarting: s.restarting.has(topic),
      interrupting: s.interrupting.has(topic),
      renaming: s.renaming.has(topic),
      muting: s.muting.has(topic),
      keeping: s.keeping.has(topic),
      team_updating: s.teamUpdating.has(topic),
    };
    return JSON.stringify({ state: "idle", header: true, muted: !!t.muted, kept: !!t.kept, busy: flags });
  });
  const busyMark = busyFacts ? rowLook(JSON.parse(busyFacts) as RowFacts).mark : null;
  const busy = busyMark?.kind === "busy" ? busyMark.label : undefined;
  const interrupting = useApp((s) => !!topic && s.interrupting.has(topic));
  const name = useApp((s) => (info?.master ? "Master" : displayName(s.state, topic)));
  const project = useApp((s) => (info?.group && s.state.groups[info.group] ? groupTitle(s.state.groups[info.group]) : undefined));
  // Another person's chat: only what the role allows; one's own in a sandbox project can be shared.
  const shared = info?.shared;
  const can = (action: ShareAction) => allows(shared, action);
  const blocked = inputBlocked(shared);
  // One the coordinator does not hear: read-only until it can be reached.
  const away = useApp((s) => unreachableWorker(info, s.endpoints));
  // Its sandbox down or its share out of reach keeps an answer or a message from it as its host does.
  const unheard = useApp((s) => outOfReach(info, s.endpoints));
  const standing = useShown(info).state;
  const down = info?.sandbox && sandboxDown(info.sandbox) ? sandboxDownNote(info.sandbox.name) : "";
  const awayNote = useApp((s) => (away ? (s.endpoints?.unreachableNote(away.name) ?? "") : down));
  const historyProvider = useApp((s) => (topic && !info?.provider ? s.history?.find((e) => e.topic === topic)?.provider : undefined));
  const provider = info?.provider ?? historyProvider;
  const stoppedEntry = useApp((s) => (topic && shared && info?.sandbox?.state === "stopped" ? s.history?.find((e) => e.topic === topic && e.exited) : undefined));
  const unreadCount = useApp((s) => unread(s.state, topic));
  const voiceTopic = useApp((s) => (s.voiceMode ? s.voiceMode.topic ?? "" : s.voiceCall ? s.voiceCallTopic ?? "" : null));
  const speakingHere = useApp((s) => !!s.speaker.current && s.speaker.current.topic === topic);
  const showThinking = useApp((s) => s.thinkingShown);
  const showToolCalls = useApp((s) => s.toolCallsShown);
  const showLiveDiffs = useApp((s) => s.liveDiffsShown);
  const progressReply = useApp((s) => (topic && s.progressReply?.topic === topic ? s.progressReply : undefined));
  const voiceOn = useApp(voiceModeOn);
  const chatMode = useApp((s) => s.chatMode);
  const [replyTo, setReplyToMessage] = useState<Message>();
  // One reference at a time: a replied-to message clears a Progress item, and the other way round.
  const setReplyTo = useCallback((m?: Message) => {
    setReplyToMessage(m);
    if (m) store.replyToProgressItem(undefined);
  }, []);
  useEffect(() => {
    if (progressReply) setReplyToMessage(undefined);
  }, [progressReply]);
  const [shown, setShown] = useState(() => filling(chat.drawnSizes(store.state, topic), 0, OPENING_TEXT));
  const [reading, setReading] = useState<Message>();
  const [photos, setPhotos] = useState(false);
  const [picture, setPicture] = useState(false);
  const [usage, setUsage] = useState(false);
  /** The chat whose agent's details are open. */
  const [details, setDetails] = useState<{ topic?: string; over?: boolean }>();
  const detailsFrom = useRef<Element>(null);
  /** The composer's line: gone while it records, and another one after. */
  const line = useRef<HTMLButtonElement>(null);
  const [teamChoices, setTeamChoices] = useState(false);
  /** A new agent in this manager's team, its screen open. */
  const [addingToTeam, setAddingToTeam] = useState(false);
  const movingHere = useApp((s) => (topic ? s.movingChats.get(topic) : undefined));
  const moveUnsupported = useApp((s) => s.moveUnsupported);
  const linkOnline = useApp((s) => s.link.kind === "online");
  const moveWorkers = useApp((s) => s.workerList);
  const movePairedWorker = useApp((s) => s.pairedWorker);
  const moveHarnesses = useApp((s) => s.harnesses);
  const moveChecked = useRef<string | undefined>(undefined);
  useEffect(() => {
    if (!linkOnline) moveChecked.current = undefined;
  }, [linkOnline]);
  const canCheckMove =
    linkOnline &&
    !!topic &&
    !!info &&
    (!unheard || !!away) &&
    canMoveChat(moveWorkers, moveHarnesses, {
      provider: info.provider,
      topicWorkerId: info.worker?.id,
      selfWorker: movePairedWorker,
      master: info.master,
      hasSandbox: !!info.sandbox,
      declared: !!info.declared,
      shared: !!info.shared,
      starting: !!info.start,
      moveUnsupported,
      moving: !!movingHere,
    });
  useEffect(() => {
    if (!topic || !canCheckMove || moveChecked.current === topic) return;
    moveChecked.current = topic;
    const from = currentComputer(moveWorkers, info.worker?.id, info.worker?.name, movePairedWorker);
    void store.moveAgent(topic, { from });
  }, [topic, canCheckMove, moveWorkers, info?.worker?.id, info?.worker?.name, movePairedWorker]);
  const [finding, setFinding] = useState<string | null>(null);
  const [match, setMatch] = useState(0);
  const [confirm, setConfirm] = useState<Confirmation>();
  const [pending, setPending] = useState<Outgoing[]>([]);
  const [dropping, setDropping] = useState(false);
  const [pinned, setPinned] = useState<Pin>();
  const [snoozing, setSnoozing] = useState(false);
  const pinsRef = useRef<HTMLDivElement>(null);

  /** What it draws from: another object once that changed. */
  const list = logged ? logged.drawn : all;
  // The window holds `shown` rows as drawn, never raw messages: hidden thinking
  // never pushes the rest behind Show earlier.
  const running = info?.state === "running";
  // Each response on its own, albums, a resolved question's pages and typed replies
  // as one, folded runs, and the running turn's status, which lives in a bar above
  // the composer, not in the list: as the kit works them out, again only as they change.
  // Days follow the reader's calendar: a new zone works them out again.
  const zone = chat.readerZone();
  // A row that reads as it did stays the same object, so it is not drawn again; the times it shows are of the zone.
  const last = useRef<{ topic?: string; zone: string; drawn: chat.ChatRows }>(undefined);
  const drawn = useMemo(
    () => {
      const held = last.current?.topic === topic && last.current?.zone === zone ? last.current.drawn : undefined;
      const drawn = chat.rows(store.state, topic, { rows: shown, showThinking, showToolCalls, showLiveDiffs, running, mode: chatMode }, held);
      last.current = { topic, zone, drawn };
      return drawn;
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [list, topic, shown, showThinking, showToolCalls, showLiveDiffs, running, zone, chatMode],
  );
  // Which routine runs are open, by run id: local to this view.
  const [routineOpen, setRoutineOpen] = useState<ReadonlySet<string>>(new Set());
  const routineOpenRef = useRef(routineOpen);
  routineOpenRef.current = routineOpen;
  const { start, rows } = drawn;
  const messages = drawn.shown;
  /** How the window counts rows, for a jump to an older reply. */
  const counting = useRef({ showThinking, showToolCalls, showLiveDiffs, mode: chatMode });
  counting.current = { showThinking, showToolCalls, showLiveDiffs, mode: chatMode };
  const group = useGroup(topic);
  /** How it stands with the agents a row's message asks. */
  const asksUnder = (row: chat.ChatRows["rows"][number]) => rowMessages(row).flatMap((m) => group!.asks.filter((ask) => ask.row === m.inGroup?.n));
  const lines = useMemo(() => linesUnder(drawn.lines), [drawn]);
  const pictures = useRef<ViewerItem[]>(undefined);
  const gallery = useMemo(() => (pictures.current = kept(pictures.current, chatMedia(logged ? chat.drawnMedia(store.state, topic) : (all ?? []), topic))), [list, topic]);
  const { found, foundRuns } = useMemo(() => {
    const runs = new Map<string, string>();
    const q = finding?.trim().toLowerCase();
    if (!q || q.length < 2) return { found: [] as string[], foundRuns: runs };
    const fold = (t: string) => t.normalize("NFD").replace(/\p{Diacritic}/gu, "").toLowerCase();
    const needle = fold(q);
    // A resolved question finds what each of its menus asked, and a receipt that stands for them all they hold.
    const asked = (m: Message) => (m.questionRun ?? []).filter((r) => r.id !== m.id && (m.answered || isResolvedMenu(r))).map((r) => "\n" + r.text).join("");
    // In chat order over what draws: a folded run's own messages stand in for its first card, so a hit shows once and only inside the window.
    const ids: string[] = [];
    for (const m of messages) {
      const run = drawn.routine.get(m.id);
      for (const part of run ? run.messages : [m]) {
        if (part.writing) continue;
        if (!fold(part.text + "\n" + (part.transcript ?? "") + asked(part)).includes(needle) || ids.includes(part.id)) continue;
        ids.push(part.id);
        if (run) runs.set(part.id, run.id);
      }
    }
    return { found: ids, foundRuns: runs };
  }, [finding, messages, drawn]);

  useEffect(() => {
    store.clearToolDetails();
    setReplyTo(undefined);
    store.replyToProgressItem(undefined);
    setShown(filling(chat.drawnSizes(store.state, topic), 0, OPENING_TEXT));
    setFinding(null);
    setUsage(false);
    setTeamChoices(false);
    store.markRead(topic);
    store.sendPresence();
    return () => store.clearToolDetails();
  }, [topic, setReplyTo]);

  useEffect(() => (topic ? store.showLiveText(topic) : undefined), [topic]);

  const lastId = messages[messages.length - 1]?.id;
  // The newest question still waiting takes 1–9 and Ctrl+Enter, whatever came after it.
  const waitingId = [...messages].reverse().find((m) => !!m.question && !m.answered && !isResolvedMenu(m) && !unheard && showsButtons(m, shared))?.id;
  // This device ended the turn: marked under it until a newer message.
  const interruptedHere = useApp((s) => !!topic && !!lastId && s.interrupted.get(topic) === lastId) && !running;
  // Vendetta marks the message too, for every device and a reload: the mark then sits under it.
  const marked = drawn.interrupted;
  const interrupted = interruptedHere && !(lastId && marked.has(lastId));
  const lastText = messages[messages.length - 1]?.text;
  const known = !topic || info !== undefined;
  const clearSearch = useCallback(() => setFinding(null), []);

  const scroll = useChatScroll({
    topic,
    known,
    list,
    logged,
    unreadCount,
    drawn,
    shown,
    setShown,
    counting,
    lastId,
    lastText,
    routineOpen,
    setRoutineOpen,
    routineOpenRef,
    found,
    foundRuns,
    setMatch,
    clearSearch,
  });
  // Pulled up past the newest message, or Refresh in the menu: the chat rereads, as on iOS.
  const refreshPull = usePullUpToRefresh(() => store.refreshAll(), scroll.scroller);

  const onReply = useCallback((m: Message) => setReplyTo(m), [setReplyTo]);
  const onRead = useCallback((m: Message) => setReading(m), []);
  const clearPending = useCallback(() => setPending([]), []);
  const closePicture = useCallback(() => setPicture(false), []);
  const closeUsage = useCallback(() => setUsage(false), []);
  const closeTeamChoices = useCallback(() => setTeamChoices(false), []);

  /** What there is to know of its agent, under its title; closed by a key, what opened it has the focus again. */
  const openDetails = useCallback(() => {
    detailsFrom.current = document.activeElement;
    setDetails({ topic });
  }, [topic]);
  /** The same over the composer's line, which closes it again. */
  const toggleDetails = useCallback(() => {
    detailsFrom.current = null;
    setDetails((open) => (open?.over && open.topic === topic ? undefined : { topic, over: true }));
  }, [topic]);
  const closeDetails = useCallback((refocus: boolean) => {
    setDetails(undefined);
    const from = detailsFrom.current ?? line.current;
    if (refocus && from instanceof HTMLElement) from.focus({ preventScroll: true });
  }, []);

  const closeSheet = useCallback(() => closeDetails(true), [closeDetails]);

  const { menu, block, toggle, menuItems, barBadge, updateLabel } = useChatBarMenu({
    topic,
    info,
    state,
    name,
    away: unheard,
    voiceOn,
    chatMode,
    unreadCount,
    starting,
    interrupting,
    onDetails: openDetails,
    onRefresh: () => refreshPull.trigger(),
    onPhotos: () => setPhotos(true),
    onSearch: () => setFinding(""),
    onUsage: () => setUsage(true),
    onSnooze: () => setSnoozing(true),
    onTeamChoices: () => setTeamChoices(true),
    onNewInTeam: () => setAddingToTeam(true),
    onPicture: () => setPicture(true),
    onConfirm: setConfirm,
  });

  /** Every figure of its usage: beside the chat where there is room, else in a dialog. */
  const openUsage = () => {
    if (!inspectorRoom) return setUsage(true);
    store.showInspectorView("usage", topic);
    store.toggleInspector(true);
  };
  const openChanges = () => {
    store.showInspectorView("changes", topic);
    store.toggleInspector(true);
  };

  if (topic && !info) {
    return (
      <main className="chat chat--empty">
        {opening ? (
          // Create replied before the chat arrived: it starts, as its own chat will say.
          <Empty icon={<Spinner size={22} label={opening.title} />} title={opening.title} />
        ) : synced && elsewhere ? (
          <Empty title="This chat isn't here">{elsewhere.split(/(https?:\/\/\S+)/).map((part, at) => (at % 2 ? <a key={at} href={part}>{part}</a> : part))}</Empty>
        ) : synced ? (
          <Empty title="This chat is gone">The agent's chat was removed. Pick another from the list.</Empty>
        ) : (
          <Empty icon={<Spinner size={22} label="Loading the chat" />} title="Loading the chat" />
        )}
      </main>
    );
  }
  // Nothing reads as empty while the chats, a resumed transcript, or a starting agent are still loading.
  // A new agent's start says itself in its message box.
  // Nor while it asks for the messages Vendetta holds of it.
  const loading = !synced ? "Loading the chat"
    : awaitingHistory && !logged ? "Loading history"
    : info?.state === "starting" && !info.start ? stateLabel.starting
    : scroll.older ? "Loading messages"
    : undefined;
  const isEmpty = !messages.length && !drawn.lines?.length;
  // Its rows are on this device or on their way: said in their place, but for a chat that has none.
  const says = logged?.says(isEmpty);
  const instead = !info?.start && !logged?.stand?.read ? says?.instead : undefined;
  const waitsForLog = !!logged && !logged.stand?.read;
  const history = logged ? undefined : info?.lacks;
  const nothing = isEmpty && !history && !loading && !waitsForLog;

  const voiceHere = voiceTopic !== null && (voiceTopic || undefined) === topic;
  // The command screen's line stands for voice mode there.
  const voiceElsewhere = voiceTopic !== null && !voiceHere && !command && !beside;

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
      <ChatHeader
        topic={topic}
        info={info}
        name={name}
        provider={provider}
        away={!!away}
        busy={busy}
        starting={starting}
        stoppedEntry={stoppedEntry}
        can={can}
        command={command}
        beside={beside}
        inspector={inspector}
        inspectorRoom={inspectorRoom}
        chatMode={chatMode}
        finding={finding}
        onToggleFinding={() => setFinding((f) => (f === null ? "" : null))}
        block={block}
        onMenu={toggle}
        menu={menu}
        menuItems={menuItems}
        barBadge={barBadge}
        updateLabel={updateLabel}
      />
      <div ref={pinsRef}>{topic && info?.pins?.length ? <PinnedStrip topic={topic} pins={info.pins} onOpen={setPinned} /> : null}</div>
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
            scroll.jumpTo(found[next], foundRuns.get(found[next]));
          }}
          done={() => setFinding(null)}
        />
      )}
      <ConnectionBanner />
      <LogNotices notices={says?.above} onAgain={() => logged?.again()} />
      <div
        className="chat__scroll"
        // Laying out the rest of its first page after opening.
        data-growing={shown < PAGE && start > 0 ? "" : undefined}
        ref={scroll.scroller}
        onClickCapture={(e) => {
          if ((e.target as Element).closest(".thinking.is-toggle, .more-button, .quiet-line, .answered__toggle, .live-edit__toggle, .tool-call__toggle, .tool-run__line")) scroll.holdOnToggle();
        }}
        onScroll={scroll.onScroll}
      >
        <div className={cx("chat__column", !refreshPull.pulling && "is-pulled")} ref={scroll.column} style={refreshPull.shift ? { translate: `0 ${-refreshPull.shift}px` } : undefined}>
          {start > 0 && (
            <button type="button" className="btn btn--secondary btn--sm earlier" onClick={() => setShown((n) => n + PAGE)}>
              Show earlier messages
            </button>
          )}
          {start === 0 && messages.length > 0 && scroll.older && (
            <div className="older" data-testid="older-messages" aria-hidden={!scroll.loadingOlder}>
              {scroll.loadingOlder && (
                <>
                  <Spinner size={14} label="Loading earlier messages" /> Loading earlier messages
                </>
              )}
            </div>
          )}
          {start === 0 && scroll.olderRefused && (
            <button type="button" className="btn btn--secondary btn--sm earlier" onClick={() => store.loadOlder(topic)}>
              Earlier messages couldn't be read · Try again
            </button>
          )}
          {!loading && instead && (
            <Empty
              icon={instead.loading && <Spinner size={22} label={instead.title} />}
              title={instead.title}
              action={
                instead.again && (
                  <Button size="sm" variant="secondary" onClick={() => logged?.again()}>
                    Try again
                  </Button>
                )
              }
            >
              {instead.hint}
            </Empty>
          )}
          {!messages.length && !history && loading && <Empty icon={<Spinner size={22} label={loading} />} title={loading} />}
          {nothing && away && <Empty title={`${away.name} can't be reached`}>Its messages show once it can be reached again.</Empty>}
          {nothing && !info?.start && !away && (
            <Empty title="No messages yet">
              {!topic ? "Vendetta commands go here." : group ? (group.closed ? null : "Name an agent with @ to ask it.") : info?.ended ? null : "Send a prompt to start."}
            </Empty>
          )}
          <LogLines lines={lines.get(null)} />
          <HoldPlace value={scroll.holdArriving}>
            {rows.map((row, index) => {
              const first = rowMessages(row)[0];
              const newDay = drawn.days[index];
              const run = "message" in row ? drawn.routine.get(row.message.id) : undefined;
              const render = (message: Message, own = drawn.looks.get(message.id)) => {
                const look = own;
                return look && (
                  <MessageRow
                    key={message.id}
                    message={message}
                    look={look}
                    waiting={message.id === waitingId}
                    gallery={gallery}
                    highlighted={found[match] === message.id}
                    referenced={scroll.flash === message.id}
                    onReply={onReply}
                    onRead={onRead}
                    onJump={scroll.jumpTo}
                    shared={shared}
                  />
                );
              };
              return (
                <Fragment key={row.id}>
                <div className="chat__item">
                  {newDay && (
                    <div className="day">
                      <span>{dayLabel(first.ts)}</span>
                    </div>
                  )}
                  {run ? (
                    <RoutineRunRow run={run} open={routineOpen.has(run.id)} onToggle={() => setRoutineOpen((open) => { const next = new Set(open); if (!next.delete(run.id)) next.add(run.id); return next; })}>
                      {run.messages.map((m) => render(m, run.looks.get(m.id)))}
                    </RoutineRunRow>
                  ) : (
                    "message" in row && render(row.message)
                  )}
                  {rowMessages(row).some((m) => m.unlogged) && <p className="row-mark">Not in the message log</p>}
                  {rowMessages(row).some((m) => marked.has(m.id)) && <InterruptedMark />}
                </div>
                {topic && group && <AskLines topic={topic} asks={asksUnder(row)} />}
                <LogLines lines={lines.get(row.id)} />
                </Fragment>
              );
            })}
          </HoldPlace>
          {interrupted && <InterruptedMark />}
          {/* What it lacks is most often its newest: said where the chat opens. */}
          {info && history && <HistoryLacks topic={info} below={messages.length > 0} />}
        </div>
      </div>
      <div className="chat__bottom">
        {!scroll.atBottom && (
          <button
            type="button"
            className="jump"
            onClick={scroll.jumpToLatest}
            aria-label="Jump to latest"
            title="Jump to latest"
          >
            <ArrowDown size={18} />
            <UnreadBadge count={unreadCount} />
          </button>
        )}
        {refreshPull.indicator}
        {voiceElsewhere && <VoicePill />}
        {speakingHere && !voiceHere && !command && !beside && <ListenBar />}
        {/* What the group's strip says, also while there is none: a screen reader hears only what changes in it. */}
        {group && (
          <span className="visually-hidden" role="status">
            {group.says}
          </span>
        )}
        <MessageBox topic={topic} info={info} away={unheard} terminal={standing === "approval" && !shared && !group ? terminalApproval(messages, (m) => showsButtons(m, shared)) : undefined}>
          {group && info && !voiceHere && <GroupStrip view={group} state={info.state} onOpen={openDetails} />}
          {topic && info?.deletion && !info.deletion.instead && !voiceHere && <DeletionLine topic={topic} note={info.deletion} />}
          {topic && movingHere?.state === "waiting" && !voiceHere && <MovingLine topic={topic} move={movingHere} />}
          {voiceHere ? (
            <VoicePanel />
          ) : topic && movingHere && movingHere.state !== "waiting" ? (
            <MovingLine topic={topic} move={movingHere} />
          ) : topic && info?.deletion?.instead ? (
            <DeletionLine topic={topic} note={info.deletion} />
          ) : topic && (group?.closed || (info?.ended && info.state === "exited")) ? (
            <div className="shared-line ended-line" role="status">
              <span>{group ? group.note : info?.ended}</span>
              <Button size="sm" variant="danger" icon={<Trash2 size={14} />} onClick={() => setConfirm(deleteConfirmation([chatTarget(topic)]))}>
                Delete
              </Button>
            </div>
          ) : away || (unheard && !blocked) ? (
            <div className="shared-line" role="status">
              <Server size={14} aria-hidden />
              <span>{awayNote}</span>
            </div>
          ) : shared && blocked ? (
            <SharedInputLine shared={shared} />
          ) : (
            <Composer
              topic={topic}
              replyTo={replyTo}
              setReplyTo={setReplyTo}
              progressReply={progressReply}
              running={group ? group.stops : running}
              group={group}
              pending={pending}
              clearPending={clearPending}
              line={line}
              onDetails={toggleDetails}
            />
          )}
        </MessageBox>
      </div>
      {dropping && <div className="drop-hint">Drop files to attach</div>}
      {reading && <Reader message={reading} onClose={() => setReading(undefined)} />}
      {photos && <ChatPhotos items={gallery} onClose={() => setPhotos(false)} />}
      {picture && topic && <ChatPictureDialog topic={topic} onClose={closePicture} />}
      {topic && group && details?.topic === topic && <GroupSheet topic={topic} view={group} onClose={closeSheet} />}
      {info && topic && !group && details?.topic === topic && <AgentInfoWindow topic={topic} info={info} name={name} provider={provider} away={!!away} under={block} over={details.over ? line : undefined} onClose={closeDetails} onUsage={openUsage} onChanges={inspectorRoom ? openChanges : undefined} onConfirm={setConfirm} />}
      {usage && topic && <UsageDialog topic={topic} onClose={closeUsage} />}
      {teamChoices && topic && <TeamChoicesDialog topic={topic} onClose={closeTeamChoices} />}
      {snoozing && topic && <SnoozeDialog topic={topic} onClose={() => setSnoozing(false)} />}
      {addingToTeam && topic && <NewChat project={project} inTeam={topic} onClose={() => setAddingToTeam(false)} />}
      {pinned && <PageViewer page={{ id: pinned.blob, fileName: `${pinned.page}.html` }} topic={topic} title={pinned.title} onClose={() => setPinned(undefined)} />}
      {confirm && <ConfirmDialog confirmation={confirm} onClose={() => setConfirm(undefined)} />}
    </main>
  );
}

/** What a chat says of its deletion that waits for its computer: in the message box's place while it waits, above it once refused. */
function DeletionLine({ topic, note }: { topic: string; note: DeletionNote }) {
  const takingBack = useApp((s) => s.takingBack.has(topic));
  return (
    <div className="shared-line ended-line" role="status">
      <Trash2 size={14} aria-hidden />
      <span>{note.text}</span>
      {note.button && (
        <Button size="sm" disabled={takingBack} onClick={() => void store.takeBackDeletion(topic)}>
          {note.button}
        </Button>
      )}
    </div>
  );
}

/** What a chat says while it waits to move or moves to another computer, with its trouble below and a way to give it up. */
function MovingLine({ topic, move }: { topic: string; move: { to: string; from?: string; state?: "waiting" | "moving"; waiting?: string; trouble?: string; busy?: boolean } }) {
  const banner = moveBanner(move.to, move.from, move.state, move.waiting, move.trouble);
  return (
    <div className="shared-line ended-line" role="status">
      <ArrowRightLeft size={14} aria-hidden />
      <div>
        <div>{banner.title}</div>
        {banner.trouble && <div className="muted">{banner.trouble}</div>}
      </div>
      {move.from && (
        <Button size="sm" disabled={move.busy} onClick={() => void store.giveUpMove(topic)}>
          {banner.cancel}
        </Button>
      )}
    </div>
  );
}
