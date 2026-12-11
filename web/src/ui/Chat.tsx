// One conversation: its messages, the bars beneath them, and the composer.
import { isManager } from "../kit/teams";
import { ArrowDown, ArrowUpRight, ArrowLeftRight, AudioLines, Bell, BellOff, Bookmark, BookmarkOff, Flame, Infinity as Lasting, ChevronDown, UnfoldVertical, Gauge, Hand, ImageIcon, Images, MessageSquareText, MoreHorizontal, PanelRightClose, PanelRightOpen, Pencil, Play, RefreshCw, RotateCw, Search, Server, Share, Share2, Square, SlidersHorizontal, SquareTerminal, StopCircle, Trash2, UserPlus, Users, X } from "lucide-react";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import * as chat from "../kit/chatState";
import { displayName, unread } from "../kit/chatState";
import { type ChatRow, type Message, type Pin, latestLine, sandboxDown, parseToolLine, rowMessages, sameRun, simpleSandbox, simpleState, simpleWorking, startable, stateLabel, topicPlace, turnStart, unreachableWorker } from "../kit/models";
import { isResolvedMenu, showsButtons } from "../kit/question";
import type * as Wire from "../kit/wire";
import { groupPlaces } from "../kit/approval";
import { canShare, shareText } from "./share";
import { store, useApp, voiceModeOn, type Outgoing } from "../model/store";
import { ApprovalBanner, ConnectionBanner, Dots, FindBar, ListenBar, QueueBar, WorkingBar } from "./Bars";
import { belowButton } from "../kit/press";
import { useShortcut } from "./shortcuts";
import { Button, ChatMark, Chip, LimitedWords, StateGlyph, type Confirmation, type MenuItem, ConfirmDialog, DeclaredMark, DeletesIn, Dialog, Empty, SandboxMark, Menu, ProviderIcon, reloadWords, Spinner, StaleFor, UnreadBadge, TeamTags, WorkerIcon, WorkerMark, cx, separator, useMenu } from "./common";
import { Composer, ComposerModes, prepareFiles } from "./Composer";
import { Markdown, StyledText, ToolLine } from "./Markdown";
import { ChatPictureDialog } from "./ChatPicture";
import { ChatPhotos } from "./Media";
import { chatMedia } from "../model/viewer";
import { MessageRow } from "./MessageRow";
import { GROWING_TEXT, OPENING_TEXT, filling } from "./opening";
import { PageViewer } from "./Pages";
import { PinnedStrip } from "./Pins";
import { SubagentStrip } from "./Subagents";
import { chatTarget, deleteConfirmation, renameConfirmation, restartAgent, restartItem, restartable, stopConfirmation, stopItem, useStopControl, useUpdateLabel } from "./chatActions";
import { NewChat } from "./NewChat";
import { TeamChoicesDialog } from "./TeamChoices";
import { UsageDialog } from "./Usage";
import { StartCard, StartStatus, useStartView } from "./Start";
import { VoicePanel, VoicePill } from "./Voice";
import { type ChatAction as ShareAction, allows, canShare as shareableChat, inputBlocked, sharedWith } from "../kit/sharing";
import { LeaveButton, SharedInputLine, SharedMark, leaveConfirmation, useLeave, useReceived } from "./Sharing";
import { ShareProject } from "./People";
import { usePullUpToRefresh } from "./touch";
import { useChatMenuItems, withPluginItems } from "./plugin/slots";

const PAGE = 60;

let dayFormat: Intl.DateTimeFormat | undefined;
function dayLabel(ts: number): string {
  dayFormat ??= new Intl.DateTimeFormat(undefined, { weekday: "long", day: "numeric", month: "long" });
  return dayFormat.format(new Date(ts));
}

function single(row?: ChatRow): Message | undefined {
  return row && "message" in row ? row.message : undefined;
}

/** A run of in-between responses as one row. While the turn works, it shows the newest line. */
function FoldedResponses({ run, active, open, onToggle }: { run: Message[]; active: boolean; open: boolean; onToggle: () => void }) {
  const last = run[run.length - 1];
  const line = active && !open ? latestLine(last) : "";
  // A tool call shows as one, with its icon, never as its line's mark.
  const call = line ? parseToolLine(line) : undefined;
  return (
    <button type="button" className={cx("folded", active && "is-active")} onClick={onToggle} aria-expanded={open}>
      {active ? <Dots /> : <MessageSquareText size={15} aria-hidden />}
      <span className="folded__text">
        <span className="folded__count">
          {run.length} in-between {run.length === 1 ? "response" : "responses"}
        </span>
        {call ? (
          <ToolLine className="folded__line folded__tool" name={call.name} detail={call.detail} />
        ) : (
          line && <span className={cx("folded__line", last.thought && "is-thinking")}>{line}</span>
        )}
      </span>
      <ChevronDown size={15} className={cx("folded__chevron", open && "is-open")} aria-hidden />
    </button>
  );
}

/** A whole message, selectable, for text too long for its bubble. */
export function Reader({ message, onClose }: { message: Message; onClose: () => void }) {
  return (
    <Dialog
      title={message.format === "progress" ? "Activity" : "Message"}
      onClose={onClose}
      wide
      actions={
        canShare() && message.text ? (
          <button type="button" className="icon-button" onClick={() => shareText(message.text)} aria-label="Share" title="Share">
            <Share size={16} />
          </button>
        ) : undefined
      }
    >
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

/** What Simple mode leaves out of a chat's menu: what models, terminals, and keeping are about. */
const SIMPLE_HIDDEN: ReadonlySet<string> = new Set([
  "Interrupt",
  "Voice mode",
  "Refresh",
  "Show in-between responses",
  "Usage & Context",
  "View terminal",
  "Change picture…",
  "Team model & effort…",
  "Keep",
  "Don’t keep",
  "Make Ephemeral",
  "Not Ephemeral",
  "Restart agent",
]);

/** A menu with no rule first, last, or twice. */
function tidyMenu(items: MenuItem[]): MenuItem[] {
  const kept = items.filter((item, i) => !item.separator || (i > 0 && !items[i - 1].separator && i < items.length - 1));
  while (kept.at(-1)?.separator) kept.pop();
  while (kept[0]?.separator) kept.shift();
  return kept;
}

/** A chat whose history could not be read: says so with Retry, or that it is read again; `above` its messages, in place of the empty chat without. */
function HistoryUnread({ topic, state, above }: { topic: string; state: Wire.TopicHistory; above: boolean }) {
  return (
    <div className={cx("chat__history", above && "is-above")} data-testid="chat-history">
      {state === "retrying" ? (
        <Empty icon={<Spinner size={22} label="Loading history" />} title="Loading history" />
      ) : (
        <Empty
          title="Couldn't load this chat's history"
          action={
            <Button size="sm" icon={<RefreshCw size={14} />} onClick={() => store.retryHistory(topic)}>
              Retry
            </Button>
          }
        />
      )}
    </div>
  );
}

/**
 * `command`: an agent's chat beside the command screen, with a way to close.
 * `beside`: a chat beside a page, with Open chat and, with `onClose`, a way to hide it.
 */
export function Chat({ topic, inspector, inspectorRoom = inspector, command, beside }: { topic?: string; inspector: boolean; inspectorRoom?: boolean; command?: "column"; beside?: { onClose?: () => void } }) {
  const info = useApp((s) => (topic ? s.view.topics[topic] : undefined));
  // Its start until the agent is ready; a chat Create replied with that has not arrived yet starts as one.
  const startView = useStartView(info?.start);
  const awaited = useApp((s) => !!topic && !info && s.opening.has(topic));
  const opened = useMemo((): Wire.Start => ({ phase: "launching", since_ms: Date.now() }), [topic, awaited]);
  const opening = useStartView(awaited ? opened : undefined);
  const all = useApp((s) => s.state.messages[topic ?? ""]);
  const synced = useApp((s) => !!s.state.epoch);
  // After a switch of endpoints, the open chat waits for the new one to name it.
  const carrying = useApp((s) => s.carrying(topic));
  const awaitingHistory = useApp((s) => !!topic && s.awaitingHistory.has(topic));
  const starting = useApp((s) => {
    const declared = topic ? s.state.topics[topic]?.declared : undefined;
    return !!declared && s.fileBusy.has(`${declared.folder} agent:${declared.id}`);
  });
  // A Stop the agent outlived reads as stopping too, until it exits.
  const busy = useApp((s) => (!topic ? undefined : s.stopping.has(topic) || s.forceStopping.has(topic) || s.state.topics[topic]?.stoppingMs !== undefined ? "Stopping" : s.restarting.has(topic) ? "Restarting" : s.interrupting.has(topic) ? "Interrupting" : s.renaming.has(topic) ? "Renaming" : s.muting.has(topic) ? (s.state.topics[topic]?.muted ? "Unmuting" : "Muting") : s.keeping.has(topic) ? (s.state.topics[topic]?.kept ? "No longer keeping" : "Keeping") : undefined));
  const ephemeraling = useApp((s) => !!topic && s.ephemeraling.has(topic));
  const interrupting = useApp((s) => !!topic && s.interrupting.has(topic));
  const stopRequested = useApp((s) => !!topic && s.stopping.has(topic));
  const forcing = useApp((s) => !!topic && s.forceStopping.has(topic));
  const stopControl = useStopControl(info?.stoppingMs);
  const restarting = useApp((s) => !!topic && s.restarting.has(topic));
  const updateLabel = useUpdateLabel(info);
  const name = useApp((s) => (info?.master ? "Master" : displayName(s.state, topic)));
  const project = useApp((s) => (info?.group ? s.state.groups[info.group]?.name : undefined));
  // Another person's chat: only what the role allows; one's own in a sandbox project can be shared.
  const shared = info?.shared;
  const can = (action: ShareAction) => allows(shared, action);
  const blocked = inputBlocked(shared);
  // Another worker's while the app is on a worker, or one the coordinator does not hear: read-only until it can be reached.
  const away = useApp((s) => unreachableWorker(info, s.endpoints));
  // Where it runs (#381), in full: out of reach, its worker says so instead.
  const place = info && !away ? topicPlace(info) : undefined;
  const direct = useApp((s) => !!s.direct);
  const pairedWorker = useApp((s) => s.pairedWorker);
  const awayNote = useApp((s) => (away ? (s.endpoints?.unreachableNote(away.name) ?? "") : ""));
  const received = useReceived(shared ? info?.group : undefined);
  const [sharing, setSharing] = useState(false);
  const provider = useApp((s) => (topic ? s.history?.find((e) => e.topic === topic)?.provider : undefined));
  const stoppedEntry = useApp((s) => (topic && shared && info?.sandbox?.state === "stopped" ? s.history?.find((e) => e.topic === topic && e.exited) : undefined));
  const unreadCount = useApp((s) => unread(s.state, topic));
  const hasQueue = useApp((s) => !!topic && (!!s.state.queues[topic] || !!s.state.droppedQueues[topic]));
  const voiceTopic = useApp((s) => (s.voiceMode ? s.voiceMode.topic ?? "" : s.voiceCall ? s.voiceCallTopic ?? "" : null));
  const speakingHere = useApp((s) => !!s.speaker.current && s.speaker.current.topic === topic);
  // Simple mode: messages and replies, in-between responses folded, no thinking or tool calls.
  const simple = useApp((s) => s.simple);
  const foldResponses = useApp((s) => s.foldResponses) || simple;
  const showThinking = useApp((s) => s.showThinking) && !simple;
  const showToolCalls = useApp((s) => s.showToolCalls) && !simple;
  const progress = useApp((s) => (topic ? s.state.progress[topic] : undefined));
  const progressReply = useApp((s) => (topic && s.progressReply?.topic === topic ? s.progressReply : undefined));
  const nameRow = useRef<HTMLDivElement>(null);
  const title = useRef<HTMLHeadingElement>(null);
  /** The team tag goes beneath the name, into the subtitle, when beside it the whole name would not fit. */
  const [tagBelow, setTagBelow] = useState(false);
  useLayoutEffect(() => {
    const row = nameRow.current;
    const heading = title.current;
    if (!row || !heading) return;
    const measure = () => {
      // The tag wherever it is now: the same width either way.
      const tag = row.parentElement?.querySelector<HTMLElement>(".chat__tag");
      if (!tag) return setTagBelow(false);
      const gap = parseFloat(getComputedStyle(row).columnGap) || 0;
      const others = [...row.children].filter((el): el is HTMLElement => el instanceof HTMLElement && el !== heading && el !== tag).reduce((sum, el) => sum + el.offsetWidth + gap, 0);
      setTagBelow(heading.scrollWidth + gap + tag.offsetWidth + others > row.clientWidth + 0.5);
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(row);
    return () => observer.disconnect();
  }, [name, topic]);
  const voiceOn = useApp(voiceModeOn);
  /** Folded runs opened in this chat. */
  const [unfolded, setUnfolded] = useState<ReadonlySet<string>>(new Set());
  const [replyTo, setReplyToMessage] = useState<Message>();
  // One reference at a time: a replied-to message clears a Progress item, and the other way round.
  const setReplyTo = useCallback((m?: Message) => {
    setReplyToMessage(m);
    if (m) store.replyToProgressItem(undefined);
  }, []);
  useEffect(() => {
    if (progressReply) setReplyToMessage(undefined);
  }, [progressReply]);
  const [shown, setShown] = useState(() => filling(all ?? [], 0, OPENING_TEXT));
  const [reading, setReading] = useState<Message>();
  const [photos, setPhotos] = useState(false);
  const [picture, setPicture] = useState(false);
  const [usage, setUsage] = useState(false);
  const [teamChoices, setTeamChoices] = useState(false);
  /** A new agent in this manager's team, its screen open. */
  const [addingToTeam, setAddingToTeam] = useState(false);
  const [finding, setFinding] = useState<string | null>(null);
  const [match, setMatch] = useState(0);
  const [confirm, setConfirm] = useState<Confirmation>();
  const deletingThis = useApp((s) => !!topic && s.deleting.has(topic));
  const leave = useLeave();
  const [pending, setPending] = useState<Outgoing[]>([]);
  const [dropping, setDropping] = useState(false);
  const [atBottom, setAtBottom] = useState(true);
  const [pinned, setPinned] = useState<Pin>();
  const pinsRef = useRef<HTMLDivElement>(null);
  const column = useRef<HTMLDivElement>(null);
  const scroller = useRef<HTMLDivElement>(null);
  // Pulled up past the newest message, or Refresh in the menu: the chat rereads, as on iOS.
  const refreshPull = usePullUpToRefresh(() => store.refreshAll(), scroller);
  const bottom = useRef(true);
  // Until then, a size change is a row the reader opened or closed.
  const held = useRef(0);
  const menu = useMenu();
  // Alt+.: this chat's actions, under its More button, ↑↓ and Enter to pick.
  useShortcut(
    "chatActions",
    () => {
      if (menu.open) return menu.close();
      const more = document.querySelector<HTMLElement>(".chat__head button[aria-label='More']");
      if (!more) return false;
      menu.openAt(belowButton(more.getBoundingClientRect()));
    },
    !!topic,
  );
  /** What a reference asked this chat to show, and the reply it showed, highlighted a moment. */
  const focus = useApp((s) => (topic && s.focus?.topic === topic ? s.focus : undefined));
  const focused = useRef(0);
  const [target, setTarget] = useState<string>();
  const [flash, setFlash] = useState<string>();

  const list = all ?? [];
  // The window holds `shown` rows as drawn, never raw messages: a long run of folded
  // in-between responses or hidden thinking never pushes the rest behind Show earlier.
  // Searching shows every message, so each match can be scrolled to.
  const folding = foldResponses && finding === null;
  const running = info?.state === "running";
  // Each response on its own, albums, a resolved question's pages and typed replies
  // as one, folded runs, and the running turn's status, which lives in a bar above
  // the composer, not in the list: as the kit works them out, again only as they change.
  const drawn = useMemo(
    () => chat.rows(store.state, topic, { rows: shown, showThinking, showToolCalls, foldResponses: folding, running }),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [list, topic, shown, showThinking, showToolCalls, folding, running],
  );
  const { start, rows, working } = drawn;
  const messages = drawn.shown;
  /** How the window counts rows, for a jump to an older reply. */
  const counting = useRef({ showThinking, showToolCalls, foldResponses: folding });
  counting.current = { showThinking, showToolCalls, foldResponses: folding };
  // What the window holds of the chat's messages.
  const windowed = useMemo(() => list.slice(start), [list, start]);
  // When this device first saw the turn run, for the working line's elapsed time.
  const [seen, setSeen] = useState(() => Date.now());
  useEffect(() => {
    if (running) setSeen(Date.now());
  }, [running, topic]);
  const since = running ? turnStart(windowed, seen, info?.turnStartedMs) : undefined;
  // Running only for background work its ended turn left: no turn's timer, the worker's time since it ended.
  const background = running && info?.backgroundJobs !== undefined ? { jobs: info.backgroundJobs, sinceMs: info.backgroundSinceMs } : undefined;
  // Simple's working line: a message sent to a conversation that is not running starts it, quietly.
  const [now, setNow] = useState(() => Date.now());
  const resumable = simple && info?.state === "exited";
  useEffect(() => {
    if (!resumable) return;
    setNow(Date.now());
    const timer = setInterval(() => setNow(Date.now()), 5000);
    return () => clearInterval(timer);
  }, [resumable, windowed.length]);
  const simpleLine = simple && info ? simpleWorking(info.state, windowed, now) : undefined;
  const gallery = useMemo(() => chatMedia(list, topic), [list, topic]);
  const byId = useMemo(() => new Map(drawn.quotable.map((m) => [m.id, m])), [drawn]);
  const found = useMemo(() => {
    const q = finding?.trim().toLowerCase();
    if (!q || q.length < 2) return [];
    const fold = (t: string) => t.normalize("NFD").replace(/\p{Diacritic}/gu, "").toLowerCase();
    const needle = fold(q);
    // A resolved question finds what each of its menus asked, and a receipt that stands for them all they hold.
    const asked = (m: Message) => (m.questionRun ?? []).filter((r) => r.id !== m.id && (m.answered || isResolvedMenu(r))).map((r) => "\n" + r.text).join("");
    return messages.filter((m) => fold(m.text + "\n" + (m.transcript ?? "") + asked(m)).includes(needle)).map((m) => m.id);
  }, [finding, messages]);

  // Approvals in a row share one panel.
  const places = useMemo(() => groupPlaces(rows.map((row) => ("message" in row ? row.message : {}))), [rows]);
  useEffect(() => setUnfolded(new Set()), [foldResponses, topic]);

  useEffect(() => {
    setReplyTo(undefined);
    store.replyToProgressItem(undefined);
    setShown(filling(store.state.messages[topic ?? ""] ?? [], 0, OPENING_TEXT));
    setFinding(null);
    setUsage(false);
    setTeamChoices(false);
    bottom.current = true;
    store.markRead(topic);
    store.sendPresence();
  }, [topic]);

  // The rest of the first page, a few screens at a time once the chat has shown.
  useEffect(() => {
    if (shown >= PAGE || !list.length) return;
    // All of it shows: a page, so what arrives next adds to it.
    if (start === 0) return setShown(PAGE);
    let timer = 0;
    // After the frame that shows what is laid out.
    const frame = requestAnimationFrame(() => {
      timer = window.setTimeout(() => setShown((n) => (n >= PAGE ? n : Math.min(PAGE, n + filling(list, n, GROWING_TEXT)))));
    });
    return () => {
      cancelAnimationFrame(frame);
      clearTimeout(timer);
    };
  }, [shown, start, list]);

  // Where following the end last put the scroller: its scroll event can
  // arrive after the content grew again, as when pages load, and must not
  // read as the reader leaving the end.
  const followed = useRef(-1);
  const scrollToBottom = useCallback((smooth = false) => {
    const el = scroller.current;
    if (!el) return;
    el.scrollTo({ top: el.scrollHeight, behavior: smooth ? "smooth" : "auto" });
    followed.current = smooth ? -1 : el.scrollTop;
  }, []);

  // Scrolled up, the message at the top of what shows and where it is on
  // screen: as content changes it is put back there. The browser's own
  // anchoring is off, as it would fight following the end.
  const anchor = useRef<{ id: string; top: number } | undefined>(undefined);
  const mark = useCallback(() => {
    const el = scroller.current;
    anchor.current = undefined;
    if (!el || bottom.current) return;
    const top = el.getBoundingClientRect().top;
    for (const row of el.querySelectorAll<HTMLElement>("[data-message]")) {
      const rect = row.getBoundingClientRect();
      if (rect.bottom > top && rect.height > 0) {
        anchor.current = { id: row.dataset.message!, top: rect.top };
        return;
      }
    }
  }, []);
  // Where holding last put the scroller: its scroll event is not the reader's,
  // and arrives after rows laid out meanwhile, such as earlier ones sized only
  // once on screen, may have moved the message again; the place stays as held.
  const heldTo = useRef(-1);
  const hold = useCallback(() => {
    const el = scroller.current;
    const held = anchor.current;
    if (!el || !held) return mark();
    const row = el.querySelector<HTMLElement>(`[data-message="${CSS.escape(held.id)}"]`);
    if (!row) return mark();
    const moved = row.getBoundingClientRect().top - held.top;
    if (Math.abs(moved) >= 0.5) {
      el.scrollTop += moved;
      heldTo.current = el.scrollTop;
    }
  }, [mark]);

  // Vendetta holds older messages than this browser: once every row held shows,
  // they load as the reader reaches the top, and laid out above, leave what shows in place.
  const older = store.hasOlder(topic);
  const loadingOlder = store.loadingOlder(topic);
  const loadOlder = useCallback(() => {
    if (!store.hasOlder(topic) || store.loadingOlder(topic)) return;
    const total = chat.rowCount(store.state, topic, 0, counting.current);
    if (total > shown) return;
    setShown(total + PAGE);
    store.loadOlder(topic);
  }, [topic, shown]);
  const nearTop = useCallback(() => {
    const el = scroller.current;
    if (!el) return false;
    // A chat that fits needs no scrolling to show more.
    return el.scrollHeight <= el.clientHeight + 1 || (!bottom.current && el.scrollTop < el.clientHeight / 2);
  }, []);
  // A short page that leaves the reader at the top, or a chat that still fits, asks for the next.
  useEffect(() => {
    if (older && !loadingOlder && start === 0 && nearTop()) loadOlder();
  }, [older, loadingOlder, start, nearTop, loadOlder]);

  // Open at the bottom, and follow new content while the reader is there or just sent something.
  const lastId = messages[messages.length - 1]?.id;
  // This device ended the turn: marked under it until a newer message.
  const interruptedHere = useApp((s) => !!topic && !!lastId && s.interrupted.get(topic) === lastId) && !running;
  // Vendetta marks the message too, for every device and a reload: the mark then sits under it.
  const marked = drawn.interrupted;
  const interrupted = interruptedHere && !(lastId && marked.has(lastId));
  const lastText = messages[messages.length - 1]?.text;
  // Only this browser's own send takes a scrolled-up reader to the end: owner messages
  // from elsewhere (another device, a relay, an agent's send to the Master) leave them there.
  const lastSentHere = !!lastId?.startsWith("local-");
  useLayoutEffect(() => {
    if (bottom.current || lastSentHere) scrollToBottom();
  }, [lastId, lastText, lastSentHere, scrollToBottom, topic]);
  useEffect(() => {
    if (store.isViewing(topic)) store.markRead(topic);
  }, [lastId, topic]);
  // The bars beneath and late content (images, code, fonts) change heights; keep the bottom in view.
  // A row the reader opens or closes grows in place, below what shows. A chat
  // opened before its agent is known shows its messages only once it is.
  const known = !topic || info !== undefined;
  useEffect(() => {
    const el = scroller.current;
    if (!el) return;
    const observer = new ResizeObserver(() => {
      if (Date.now() < held.current) {
        // No scroll reports where that left the reader.
        const near = el.scrollHeight - el.scrollTop - el.clientHeight < 80;
        bottom.current = near;
        setAtBottom(near);
      } else if (bottom.current) scrollToBottom();
      else hold();
    });
    observer.observe(el);
    if (column.current) observer.observe(column.current);
    return () => observer.disconnect();
  }, [scrollToBottom, hold, known]);
  // Scrolled up, what arrives, grows, or leaves the window above, and the
  // pinned strip coming and going, leave what shows where it was on screen.
  useLayoutEffect(() => {
    if (!bottom.current) hold();
  });
  // Opening settles over a moment; follow it while still at the bottom.
  useEffect(() => {
    const timers = [100, 350, 800].map((ms) => setTimeout(() => bottom.current && scrollToBottom(), ms));
    return () => timers.forEach(clearTimeout);
  }, [topic, scrollToBottom]);

  // A reference opens its reply where it is, rendering older messages as needed, or else the chat's end.
  useEffect(() => {
    if (!focus || !topic || !known || focused.current === focus.token) return;
    focused.current = focus.token;
    store.consumeFocus(focus.token);
    void (async () => {
      const id = focus.anchor ? await store.findReply(topic, focus.anchor) : undefined;
      if (!id) {
        if (focus.anchor) store.showToast("That reply isn’t in this chat; showing its end", true);
        bottom.current = true;
        scrollToBottom();
        return;
      }
      const held = store.state.messages[topic] ?? [];
      const index = held.findIndex((m) => m.id === id);
      bottom.current = false;
      setFinding(null);
      setShown((n) => Math.max(n, chat.rowCount(store.state, topic, index, counting.current) + 1));
      setTarget(id);
    })();
  }, [focus, topic, known, scrollToBottom]);
  useEffect(() => {
    if (!target) return;
    const el = scroller.current?.querySelector(`[data-message="${CSS.escape(target)}"]`);
    if (!el) return;
    bottom.current = false;
    // A reply taller than the chat shows from its start.
    const tall = el.getBoundingClientRect().height > (scroller.current?.clientHeight ?? 0) * 0.8;
    el.scrollIntoView({ block: tall ? "start" : "center" });
    // Held from here: the scroll's own event comes a frame later, and a render
    // before it would put back the row that showed at the end.
    mark();
    setTarget(undefined);
    setFlash(target);
  }, [target, rows, mark]);
  useEffect(() => {
    if (!flash) return;
    const timer = setTimeout(() => setFlash(undefined), 2400);
    return () => clearTimeout(timer);
  }, [flash]);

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
  const closePicture = useCallback(() => setPicture(false), []);
  const closeUsage = useCallback(() => setUsage(false), []);
  const closeTeamChoices = useCallback(() => setTeamChoices(false), []);

  const pluginItems = useChatMenuItems(topic, info ? info.state !== "exited" : true);
  const allMenuItems = [
    // First in an agent's chat and always there, so its place never moves; it works only mid-turn.
    ...(topic && can("interrupt") && !info?.start && !away ? [{ label: "Interrupt", icon: <Hand size={15} />, disabled: !running || interrupting, onSelect: () => void store.interruptAgent(topic) }, separator] : []),
    ...(topic && shareableChat(info) && !away ? [{ label: "Share project…", icon: <Share2 size={15} />, onSelect: () => setSharing(true) }, separator] : []),
    ...(voiceOn && can("send") && !away ? [{ label: "Voice mode", icon: <AudioLines size={15} />, onSelect: () => store.startVoiceMode(topic) }] : []),
    { label: "Search in chat", icon: <Search size={15} />, onSelect: () => setFinding("") },
    { label: "Photos and Videos", icon: <Images size={15} />, onSelect: () => setPhotos(true) },
    { label: "Refresh", icon: <RotateCw size={15} />, onSelect: () => refreshPull.trigger() },
    { label: "Show in-between responses", icon: <UnfoldVertical size={15} />, checked: !foldResponses, onSelect: () => store.setFoldResponses(!foldResponses) },
    ...(topic
      ? [
          { label: "Usage & Context", icon: <Gauge size={15} />, onSelect: () => setUsage(true) },
          ...(away ? [] : [{ label: "View terminal", icon: <SquareTerminal size={15} />, onSelect: () => store.inspect(topic) }]),
          // A declared agent's file names it.
          ...(info?.master || info?.declared || shared || away ? [] : [{ label: "Rename", icon: <Pencil size={15} />, onSelect: () => setConfirm(renameConfirmation(topic)) }]),
          ...(shared || away ? [] : [{ label: "Change picture…", icon: <ImageIcon size={15} />, onSelect: () => setPicture(true) }]),
          // What the agents a manager starts run on.
          ...(info?.manager && !info.master && !shared && !away ? [{ label: "Team model & effort…", icon: <SlidersHorizontal size={15} />, onSelect: () => setTeamChoices(true) }] : []),
          ...(info?.manager && !info.master && !shared && !simple && !away ? [{ label: "New agent in team…", icon: <UserPlus size={15} />, onSelect: () => setAddingToTeam(true) }] : []),
          {
            label: info?.muted ? "Unmute" : "Mute",
            icon: info?.muted ? <Bell size={15} /> : <BellOff size={15} />,
            disabled: busy === "Muting" || busy === "Unmuting",
            onSelect: () => void store.muteAgent(topic, !info?.muted),
          },
          // Auto-delete never removes the Master; a shared chat's keeping is its sharer's. Read-only, its
          // worker out of reach: nothing below changes it.
          ...(info?.master || shared || away
            ? []
            : [
                {
                  label: info?.kept ? "Don’t keep" : "Keep",
                  icon: info?.kept ? <BookmarkOff size={15} /> : <Bookmark size={15} />,
                  disabled: busy === "Keeping" || busy === "No longer keeping",
                  onSelect: () => void store.keepAgent({ topic }, !info?.kept),
                },
                // Ephemeral and kept exclude each other: Vendetta clears the other.
                ...(info?.declared
                  ? []
                  : [
                      {
                        label: info?.ephemeral ? "Not Ephemeral" : "Make Ephemeral",
                        icon: info?.ephemeral ? <Lasting size={15} /> : <Flame size={15} />,
                        disabled: ephemeraling,
                        onSelect: () => void store.ephemeralAgent({ topic }, !info?.ephemeral),
                      },
                    ]),
              ]),
          // Stopping and deleting stay with the sharer; the person may only leave.
          ...(away
            ? []
            : shared
            ? received
              ? [separator, { label: `Leave ${received.by}’s project`, icon: <ArrowLeftRight size={15} />, danger: true, onSelect: () => setConfirm(leaveConfirmation(received, leave)) }]
              : []
            : [
          separator,
          ...(info?.declared && startable(info.declared) ? [{ label: "Start agent", icon: <Play size={15} />, disabled: starting, onSelect: () => void store.startDeclared(info.declared!.folder, info.declared!.id, name) }] : []),
          // On the harness build a launch starts now.
          ...(restartable(info, !!away) ? [restartItem(topic, restarting, setConfirm)] : []),
          // A starting agent cannot be stopped: Delete ends its start.
          ...((simple && info?.state !== "running" && info?.state !== "starting") || info?.start || away ? [] : [stopItem(topic, stopControl, {
            label: info?.declared ? "Pause agent" : "Stop agent",
            icon: <StopCircle size={15} />,
            danger: true,
            disabled: info?.state === "exited" || stopRequested,
            onSelect: () =>
              info?.declared ? setConfirm(stopConfirmation(info)) : setConfirm({
                title: "Stop this agent?",
                message: simple ? "The agent stops; its chat stays, and it picks up where it left off when you write to it again." : "The agent process exits; its conversation is kept and resumes with your next prompt or from History.",
                confirm: "Stop agent",
                danger: true,
                onConfirm: () => void store.stopAgent(topic),
              }),
          }, forcing, setConfirm)]),
          {
            label: "Delete agent and chat",
            icon: <Trash2 size={15} />,
            danger: true,
            disabled: deletingThis,
            onSelect: () => setConfirm(deleteConfirmation([chatTarget(topic)])),
          },
            ]),
        ]
      : [{ label: "Agents", icon: <Users size={15} />, onSelect: () => store.send("/agents") }]),
  ];
  // Simple mode keeps searching, photos, sharing, muting, renaming, stopping, deleting, and leaving.
  const menuItems = withPluginItems(simple ? tidyMenu(allMenuItems.filter((item) => !SIMPLE_HIDDEN.has(item.label))) : allMenuItems, pluginItems);

  if (topic && !info) {
    return (
      <main className="chat chat--empty">
        {opening ? (
          // Create replied before the chat arrived: it starts, as its own chat will say.
          <Empty icon={<Spinner size={22} label={opening.title} />} title={opening.title} />
        ) : synced && !carrying ? (
          <Empty title="This chat is gone">The agent’s chat was removed. Pick another from the list.</Empty>
        ) : (
          <Empty icon={<Spinner size={22} label="Loading the chat" />} title="Loading the chat" />
        )}
      </main>
    );
  }
  // Nothing reads as empty while the chats, a resumed transcript, or a starting agent are still loading.
  // A new agent's start says itself above the composer.
  const loading = !synced ? "Loading the chat" : awaitingHistory ? "Loading history" : info?.state === "starting" && !info.start ? stateLabel.starting : undefined;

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
      <header className="chat__head">
        <ChatMark master={info?.master} state={info && simple ? simpleState(info.state) : info?.state} avatar={info?.avatar} team={isManager(info)} dim={!!away || sandboxDown(simple ? simpleSandbox(info?.sandbox) : info?.sandbox) || (!!info?.shared && info.shared.state !== "linked")} />
        <div className="chat__title">
          <div className="chat__name" ref={nameRow}>
            <h1 ref={title}>{name}</h1>
            {!tagBelow && <TeamTags topic={topic} opens className="chat__tag" />}
            {/* Its place below names the sandbox. */}
            <SandboxMark sandbox={simple ? simpleSandbox(info?.sandbox) : info?.sandbox} named={false} />
            {/* Its worker at a glance; hovering names it. */}
            {info?.worker && <WorkerIcon worker={info.worker} size={13} className="chat__worker" />}
            {away && <WorkerMark names={[away.name]} unreachable symbol={false} />}
            <SharedMark shared={shared} />
            <DeclaredMark declared={info?.declared} />
            {info?.muted && (
              <span className="chat__chip" role="img" aria-label="Muted" title="Muted: no notifications but its alerts">
                <Chip active icon={<BellOff size={12} aria-hidden />}>Muted</Chip>
              </span>
            )}
            {info?.kept && (
              <span className="chat__chip" role="img" aria-label="Kept" title="Kept: never deleted automatically">
                <Chip active icon={<Bookmark size={12} aria-hidden />}>Kept</Chip>
              </span>
            )}
            {info?.ephemeral && (
              <span className="chat__chip" role="img" aria-label="Ephemeral" title="Ephemeral: deleted after a while idle">
                <Chip active icon={<Flame size={12} aria-hidden />}>Ephemeral</Chip>
              </span>
            )}
            {info?.reloadPending && (
              <span className="chat__chip" role="img" aria-label={reloadWords(simple).label} title={reloadWords(simple).title}>
                <Chip icon={<RefreshCw size={12} aria-hidden />}>Updating tools</Chip>
              </span>
            )}
            {busy && <Spinner size={13} label={busy} className="chat__busy" />}
          </div>
          <p>
            {tagBelow && <TeamTags topic={topic} opens className="chat__tag line-tag" />}
            {info ? (
              <>
                {/* Simple says only that the agent works or needs you; ready and not running look alike. */}
                {away ? (
                  <span className="chat__state">Unreachable</span>
                ) : info.start ? (
                  <StartStatus start={info.start} className="chat__state" />
                ) : !(simple && simpleState(info.state) === "idle") && (
                  <>
                    <StateGlyph state={simple ? simpleState(info.state) : info.state} size={8} />
                    <span className={cx("chat__state", info.state === "limited" && "tone-limit-text")}>{info.state === "limited" ? <LimitedWords resetsMs={info.limitResetsMs} /> : simple && info.state === "starting" ? "Starting…" : stateLabel[simple ? simpleState(info.state) : info.state]}</span>
                  </>
                )}
                <StaleFor staleMs={info.staleMs} className="chat__stale" />
                {updateLabel && <span className="chat__update">{updateLabel}</span>}
                {!info.start && <DeletesIn deletesMs={info.deletesMs} className="chat__deletes" />}
                {project && <span className="chat__project">{project}</span>}
                {place && (
                  <span className="chat__place" title={`Runs on ${place.full}`}>
                    {place.full}
                  </span>
                )}
                {/* The provider as its mark, as iOS's header shows it. */}
                {provider && !simple && <ProviderIcon provider={provider} className="chat__provider" />}
                {shared ? <span className="chat__shared">Shared by {shared.by}</span> : sharedWith(info.shares) && <span className="chat__shared">{sharedWith(info.shares)}</span>}
              </>
            ) : (
              <span>Vendetta commands</span>
            )}
          </p>
        </div>
        {command === "column" ? (
          <div className="chat__actions">
            {topic && (
              <Button size="sm" variant="ghost" onClick={() => store.show({ kind: "topic", topic })}>
                Full chat
              </Button>
            )}
            <Button variant="ghost" label="Close agent" icon={<X size={18} />} onClick={() => store.lookAt(undefined)} />
          </div>
        ) : beside ? (
          <div className="chat__actions">
            {topic && (
              <Button size="sm" variant="ghost" icon={<ArrowUpRight size={14} />} onClick={() => store.show({ kind: "topic", topic })}>
                Open chat
              </Button>
            )}
            {beside.onClose && <Button variant="ghost" label="Hide chat" icon={<ChevronDown size={18} />} onClick={beside.onClose} />}
          </div>
        ) : (
        <div className="chat__actions">
          {info?.declared && startable(info.declared) && (
            <Button size="sm" icon={<Play size={14} />} busy={starting} onClick={() => void store.startDeclared(info.declared!.folder, info.declared!.id, name)}>
              Start
            </Button>
          )}
          {updateLabel && topic && restartable(info, !!away) && (
            <Button size="sm" icon={<RefreshCw size={14} />} busy={restarting} onClick={() => void restartAgent(topic, setConfirm)}>
              Restart
            </Button>
          )}
          {stoppedEntry && can("resume") && !away && (
            <Button size="sm" icon={<Play size={14} />} onClick={() => void store.resumeAgent(stoppedEntry)}>
              Start
            </Button>
          )}
          {received && <LeaveButton id={received.id} by={received.by} project={received.project} compact />}
          {/* Simple mode: the title and ⋯, which holds search and sharing. */}
          {!simple && topic && shareableChat(info) && !away && <Button variant="ghost" label="Share project" icon={<Share2 size={18} />} onClick={() => setSharing(true)} />}
          {!simple && voiceOn && can("send") && !info?.start && !away && <Button variant="ghost" label="Voice mode" icon={<AudioLines size={18} />} onClick={() => store.startVoiceMode(topic)} />}
          {!simple && <Button variant="ghost" label="Search in chat" icon={<Search size={18} />} onClick={() => setFinding((f) => (f === null ? "" : null))} pressed={finding !== null} />}
          {!simple && topic && !inspector && !away && <Button variant="ghost" label="View terminal" icon={<SquareTerminal size={18} />} onClick={() => store.inspect(topic)} />}
          {topic && inspectorRoom && (
            <Button
              variant="ghost"
              label={inspector ? "Hide details" : "Show details"}
              icon={inspector ? <PanelRightClose size={18} /> : <PanelRightOpen size={18} />}
              pressed={inspector}
              onClick={() => store.toggleInspector()}
            />
          )}
          <Button variant="ghost" label="More" icon={<MoreHorizontal size={18} />} onClick={menu.fromButton} />
        </div>
        )}
        {menu.at && <Menu items={menuItems} at={menu.at} onClose={menu.close} />}
      </header>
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
            jumpTo(found[next]);
          }}
          done={() => setFinding(null)}
        />
      )}
      <ConnectionBanner />
      {info?.state === "approval" && <ApprovalBanner project={project} call={(info.tools ?? []).filter((t) => !t.done).at(-1)} answerable={messages.some((m) => m.approval && !m.approval.decision && showsButtons(m, shared))} />}
      <div
        className="chat__scroll"
        // Laying out the rest of its first page after opening.
        data-growing={shown < PAGE && start > 0 ? "" : undefined}
        ref={scroller}
        onClickCapture={(e) => {
          if ((e.target as Element).closest(".thinking.is-toggle, .more-button, .folded, .asked__line")) held.current = Date.now() + 1000;
        }}
        onScroll={(e) => {
          const el = e.currentTarget;
          if (bottom.current && Math.abs(el.scrollTop - followed.current) < 1) {
            if (el.scrollHeight - el.scrollTop - el.clientHeight >= 1) scrollToBottom();
            return;
          }
          const near = el.scrollHeight - el.scrollTop - el.clientHeight < 80;
          bottom.current = near;
          if (near !== atBottom) setAtBottom(near);
          if (Math.abs(el.scrollTop - heldTo.current) < 1) {
            // Holding moved it: the anchor is where it was held, not where this finds it.
            heldTo.current = -1;
            hold();
          } else mark();
          if (start === 0 && nearTop()) loadOlder();
        }}
      >
        <div className={cx("chat__column", !refreshPull.pulling && "is-pulled")} ref={column} style={refreshPull.shift ? { translate: `0 ${-refreshPull.shift}px` } : undefined}>
          {start > 0 && (
            <button type="button" className="btn btn--secondary btn--sm earlier" onClick={() => setShown((n) => n + PAGE)}>
              Show earlier messages
            </button>
          )}
          {start === 0 && older && (
            <div className="older" data-testid="older-messages" aria-hidden={!loadingOlder}>
              {loadingOlder && (
                <>
                  <Spinner size={14} label="Loading earlier messages" /> Loading earlier messages
                </>
              )}
            </div>
          )}
          {topic && info?.history && <HistoryUnread topic={topic} state={info.history} above={messages.length > 0} />}
          {!messages.length && !info?.history && loading && <Empty icon={<Spinner size={22} label={loading} />} title={loading} />}
          {!messages.length && !info?.history && !loading && away && <Empty title={`${away.name} can't be reached`}>{pairedWorker ? undefined : direct ? "Its messages show once the coordinator is back." : "Its messages show once it links again."}</Empty>}
          {!messages.length && !info?.history && !loading && !info?.start && !away && (
            <Empty title="No messages yet">
              {!topic ? "Vendetta commands go here." : info?.ended ? null : "Send a prompt to start."}
            </Empty>
          )}
          {rows.map((row, index) => {
            const place = places[index] ?? "none";
            const first = rowMessages(row)[0];
            const before = rows[index - 1] && rowMessages(rows[index - 1]);
            const newDay = !before || new Date(before[before.length - 1].ts).toDateString() !== new Date(first.ts).toDateString();
            // A folded run stands alone.
            const previous = single(rows[index - 1]);
            const following = single(rows[index + 1]);
            const render = (message: Message, firstInRun: boolean, lastInRun: boolean) => (
              <MessageRow
                key={message.id}
                message={message}
                target={message.replyTo ? byId.get(message.replyTo) : undefined}
                latest={message.id === lastId}
                running={running}
                firstInRun={firstInRun}
                lastInRun={lastInRun}
                gallery={gallery}
                highlighted={found[match] === message.id}
                referenced={flash === message.id}
                onReply={onReply}
                onRead={onRead}
                onJump={jumpTo}
                place={"message" in row && row.message === message ? place : "none"}
                shared={shared}
              />
            );
            const toggle = () =>
              setUnfolded((set) => {
                const next = new Set(set);
                if (!next.delete(row.id)) next.add(row.id);
                return next;
              });
            return (
              <div key={row.id} className="chat__item">
                {newDay && (
                  <div className="day">
                    <span>{dayLabel(first.ts)}</span>
                  </div>
                )}
                {"message" in row ? (
                  render(row.message, !previous || newDay || !sameRun(previous, row.message), !following || !sameRun(row.message, following))
                ) : (
                  <>
                    <FoldedResponses run={row.responses} active={index === working} open={unfolded.has(row.id)} onToggle={toggle} />
                    {unfolded.has(row.id) &&
                      row.responses.map((message, offset) => {
                        const next = row.responses[offset + 1];
                        return render(message, offset === 0 || !sameRun(row.responses[offset - 1], message), !next || !sameRun(message, next));
                      })}
                  </>
                )}
                {rowMessages(row).some((m) => marked.has(m.id)) && <InterruptedMark />}
              </div>
            );
          })}
          {interrupted && <InterruptedMark />}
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
        {refreshPull.indicator}
        {voiceElsewhere && <VoicePill />}
        {speakingHere && !voiceHere && !command && !beside && <ListenBar />}
        {topic && info?.start && <StartCard topic={topic} start={info.start} />}
        {topic && hasQueue && !running && !away && <QueueBar topic={topic} />}
        {((simple ? !!simpleLine : running) || !!progress) && <WorkingBar working={simple ? !!simpleLine : running} label={simple ? simpleLine : undefined} since={running ? since : undefined} progress={progress} topic={topic} queued={topic && hasQueue && running ? topic : undefined} background={simple ? undefined : background} accessory={!voiceHere && !blocked && !away && !simple ? <ComposerModes topic={topic} compact /> : undefined} />}
        {topic && info?.subagents?.length ? <SubagentStrip subagents={info.subagents} /> : null}
        {topic && info?.ended && info.state === "exited" ? (
          <div className="shared-line ended-line" role="status">
            <span>{info.ended}</span>
            <Button size="sm" variant="danger" icon={<Trash2 size={14} />} onClick={() => setConfirm(deleteConfirmation([chatTarget(topic)]))}>
              Delete
            </Button>
          </div>
        ) : away ? (
          <div className="shared-line" role="status">
            <Server size={14} aria-hidden />
            <span>{awayNote}</span>
          </div>
        ) : shared && blocked ? (
          <SharedInputLine shared={shared} />
        ) : voiceHere ? (
          <VoicePanel />
        ) : (
          <Composer
            topic={topic}
            replyTo={replyTo}
            setReplyTo={setReplyTo}
            progressReply={progressReply}
            running={running}
            queuing={!!startView?.queues}
            pending={pending}
            clearPending={clearPending}
          />
        )}
      </div>
      {dropping && <div className="drop-hint">Drop files to attach</div>}
      {reading && <Reader message={reading} onClose={() => setReading(undefined)} />}
      {photos && <ChatPhotos items={gallery} onClose={() => setPhotos(false)} />}
      {picture && topic && <ChatPictureDialog topic={topic} onClose={closePicture} />}
      {usage && topic && <UsageDialog topic={topic} onClose={closeUsage} />}
      {teamChoices && topic && <TeamChoicesDialog topic={topic} onClose={closeTeamChoices} />}
      {addingToTeam && topic && <NewChat project={project} inTeam={topic} onClose={() => setAddingToTeam(false)} />}
      {pinned && <PageViewer page={{ id: pinned.blob, fileName: `${pinned.page}.html` }} topic={topic} title={pinned.title} onClose={() => setPinned(undefined)} />}
      {confirm && <ConfirmDialog confirmation={confirm} onClose={() => setConfirm(undefined)} />}
      {sharing && topic && project && <ShareProject project={project} onClose={() => setSharing(false)} />}
    </main>
  );
}

/** Where the owner cut an agent's turn short. */
function InterruptedMark() {
  return (
    <p className="interrupted-mark" role="status">
      <Square size={10} fill="currentColor" aria-hidden /> Interrupted
    </p>
  );
}
