// One message in a chat: its bubble, media, question card, and actions.
import { AlertCircle, ChevronRight, AppWindow, FilePen, FileText, Globe, Highlighter, BellRing, Bot, Brain, CalendarClock, Clock, Mic, UsersRound, Link, Loader2, Check, CheckCheck, CircleCheck, CircleX, Copy, CornerUpLeft, History, MoreHorizontal, RotateCw, ScrollText, Share, Trash2, User, Volume2, Puzzle, SquareTerminal, Terminal, Wrench } from "lucide-react";
import { type ReactNode, memo, useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { type AlertSound, alertLabel } from "../kit/alerts";
import { type Blob, type Message, type Origin, originLabel, originTitle, sourceLabel, takesInput } from "../kit/models";
import { isVideo, isVisual } from "../kit/media";
import { noteForMe, noteHeading, photoLink } from "../kit/mentions";
import type { LiveEdit, Note, Part, SharedFrom, ToolRun, WorkKind } from "../kit/wire";
import { type ViewerItem, openMedia } from "../model/viewer";
import { pageLinkTarget, pageName } from "../kit/pages";
import { isReference, linkedReference } from "../kit/references";
import { questionCard, showsButtons } from "../kit/question";
import { serverLink } from "../kit/serverLink";
import { outOfReach } from "../kit/rowLook";
import { formatTime } from "../kit/time";
import type { Writer } from "../kit/group";
import { REQUESTS, UNCONFIRMED, parseRoute, store, useApp } from "../model/store";
import * as chat from "../kit/chatState";
import type { MessageLook } from "../kit/chatState";
import { type MenuItem, Button, Dialog, Menu, cx, separator, useMenu } from "./common";
import { type LinkHandler, linkified, Markdown, mentionLinked, mentionMarkdown, MoreButton, StyledText } from "./Markdown";
import { usePacedText } from "./PacedMarkdown";
import { AudioBubble, AudioFile, DocumentBubble, ImageGrid, UploadProgress } from "./Media";
import { MarkedReply } from "./MarkedReply";
import { PageMarksReply } from "./PageMarksReply";
import { resendMarked } from "./markResend";
import { markableItems, openMarks } from "./MarkEditor";
import { PageCard } from "./Pages";
import { LiveEdits, UncommittedDiffLink } from "./LiveEdits";
import { ToolCallPart } from "./ToolCallPart";
import { TimerCard } from "./Timer";
import { AnsweredCard, ChoiceButtons, QuestionCard, ResolvedQuestion } from "./QuestionCard";
import { ApprovalCard } from "./ApprovalCard";
import { WriterLine } from "./Group";
import { SecretCard } from "./SecretCard";
import { ProgressCard, ProgressItemQuote, ProgressUpdateLine } from "./Progress";
import { cardOf } from "../kit/approval";
import { canShare, shareText } from "./share";

function isPage(blob: Blob) {
  return blob.mime === "text/html";
}

/** A dropped prompt again, as a new message: a marked one whole, with its pictures and clips. */
function resendDropped(message: Message) {
  if (message.marks?.length) void resendMarked(message);
  else store.send(message.resendText ?? "", message.topic);
}

/** What the agent did with a prompt Vendetta accepted: queued, read, dropped (with Resend while the chat takes input), or cancelled. */
function ReceiptMark({ message }: { message: Message }) {
  const open = useApp((s) => takesPrompt(s, message.topic));
  switch (message.receipt) {
    case "waiting":
      return (
        <span className="receipt" title={chat.isHeld(message) ? "It waits in this browser until Vendetta answers" : "Vendetta has it; the agent has not read it yet"}>
          <Clock size={12} aria-hidden /> {message.reason ?? "Queued"}
        </span>
      );
    case "read":
      return (
        <span className="receipt" title="The agent has it in its input">
          Read
        </span>
      );
    case "dropped": {
      const text = message.resendText;
      return (
        <span className="receipt receipt--dropped">
          <AlertCircle size={12} aria-hidden /> Not delivered
          {(text || !!message.marks?.length) && (
            <button
              type="button"
              className="receipt__resend"
              disabled={!open}
              title={open ? "Send it again, as a new message" : "The chat takes no prompt now"}
              onClick={() => resendDropped(message)}
            >
              Resend
            </button>
          )}
        </span>
      );
    }
    case "cancelled":
      return (
        <span className="receipt" title="You took it back; it was never sent">
          <CircleX size={12} aria-hidden /> Cancelled
        </span>
      );
    default:
      return null;
  }
}

/** The press that stops the running turn so the waiting prompt goes next. */
export const SEND_NOW = "n:now";

/** Whether the chat takes a prompt now, as Resend needs: it takes input, on a live link. */
function takesPrompt(s: typeof store, topic?: string): boolean {
  return !!topic && !!s.state.topics[topic] && takesInput(s.state.topics[topic].state) && s.link.kind === "online";
}

export function DeliveryMark({ message }: { message: Message }) {
  // Once Vendetta accepted a prompt, what the agent did with it says more than how it arrived.
  if (message.receipt && message.delivery !== "failed" && message.delivery !== "rejected") return <ReceiptMark message={message} />;
  switch (message.delivery) {
    case "sending":
      return <Loader2 className="spin" size={12} aria-label="Sending" />;
    case "queued":
      return <Check size={13} aria-label="Sent" />;
    case "delivered":
      return <CheckCheck size={13} aria-label="Delivered" />;
    case "accepted":
      return <CircleCheck size={13} className="tone-live-text" aria-label="Accepted" />;
    case "rejected":
      return <RejectedMark message={message} />;
    case "failed":
      // Refused for its sandbox: the worker's sentence says why, and sending again would not help.
      if (!message.offersSendAgain) {
        return (
          <span className="failed-mark is-refused" role="status">
            <AlertCircle size={13} aria-hidden />
            {message.error ?? "Not sent"}
          </span>
        );
      }
      return <FailedMark message={message} />;
    default:
      return null;
  }
}

/** Said for a refusal the worker gave no reason for. */
export const REFUSED = "The agent didn't take it";

/** A message the worker refused: its mark opens why, and a refused voice note offers to go once more. */
function RejectedMark({ message }: { message: Message }) {
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLSpanElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  const id = useId();
  const voice = message.kind === "voice";
  useEffect(() => {
    if (!open) return;
    // Escape closes it alone, before the chat's own Escape; a press elsewhere closes it too.
    const key = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.preventDefault();
      event.stopPropagation();
      setOpen(false);
      button.current?.focus();
    };
    const press = (event: PointerEvent) => {
      if (!ref.current?.contains(event.target as Node)) setOpen(false);
    };
    window.addEventListener("keydown", key, true);
    document.addEventListener("pointerdown", press, true);
    return () => {
      window.removeEventListener("keydown", key, true);
      document.removeEventListener("pointerdown", press, true);
    };
  }, [open]);
  return (
    <span className="refused" ref={ref}>
      <button
        ref={button}
        type="button"
        className="refused__mark"
        onClick={() => setOpen((was) => !was)}
        aria-expanded={open}
        aria-controls={open ? id : undefined}
        aria-label="Not taken"
        title="Shows why"
      >
        <CircleX size={13} aria-hidden />
        {voice && "Refused"}
      </button>
      {/* A refused voice note is not typed again as text is: it offers to go once more. */}
      {voice && message.offersSendAgain && (
        <button type="button" className="failed-mark refused__retry" onClick={() => store.resend(message)} title="Send again">
          Retry
        </button>
      )}
      {open && (
        <span id={id} className="refused__why" role="note">
          <span className="refused__title">Not taken</span>
          <span className="refused__reason">{message.reason?.trim() || REFUSED}</span>
          {/* Any refusal can go again, as on iOS; one refused for its sandbox says why instead. */}
          {message.offersSendAgain && (
            <Button
              size="sm"
              variant="secondary"
              icon={<RotateCw size={14} />}
              onClick={() => {
                setOpen(false);
                void store.resend(message);
              }}
            >
              Send again
            </Button>
          )}
        </span>
      )}
    </span>
  );
}

/** A send that failed: one Vendetta may already have asks before it goes again. */
function FailedMark({ message }: { message: Message }) {
  const asks = message.error === UNCONFIRMED;
  const [asking, setAsking] = useState(false);
  return (
    <>
      <button
        type="button"
        className="failed-mark"
        onClick={() => (asks ? setAsking(true) : store.resend(message))}
        title={asks ? "Asks to send it again or discard it" : "Send again"}
        aria-haspopup={asks ? "dialog" : undefined}
      >
        <AlertCircle size={13} aria-hidden />
        {message.error ?? "Not sent"}
        <span className="failed-mark__retry">Retry</span>
      </button>
      {asking && <SendAgain message={message} onClose={() => setAsking(false)} />}
    </>
  );
}

/** Asks before a send nothing confirmed goes again. */
function SendAgain({ message, onClose }: { message: Message; onClose: () => void }) {
  return (
    // Its clicks stay its own, not the row's or the card's it shows over.
    <span hidden onClick={(event) => event.stopPropagation()} onContextMenu={(event) => event.stopPropagation()}>
      <Dialog
        title="Send this again?"
        onClose={onClose}
        className="dialog--confirm"
        footer={
          <>
            <Button
              variant="danger"
              onClick={() => {
                onClose();
                store.discard(message);
              }}
            >
              Discard
            </Button>
            <Button
              variant="primary"
              onClick={() => {
                onClose();
                void store.resend(message);
              }}
            >
              Send again
            </Button>
          </>
        }
      >
        <p className="muted">{message.clientId && chat.mayRunTwice(store.state, message.clientId) ? REQUESTS.againTwice : REQUESTS.againOnce}</p>
      </Dialog>
    </span>
  );
}

/** The message a reply quotes: its preview and who wrote it, as the kit works them out. */
export function ReplyQuote({ text, from, onClick }: { text: string; from?: string | null; onClick?: () => void }) {
  return (
    <button type="button" className="reply-quote" onClick={onClick} disabled={!onClick}>
      {from && <span className="reply-quote__who">{from}</span>}
      <span className="reply-quote__text">{text}</span>
    </button>
  );
}

const WORK_ICONS: Record<WorkKind, typeof Bot> = { read: FileText, edit: FilePen, run: SquareTerminal, web: Globe, agent: UsersRound, other: Wrench, think: Brain };

/** The agent's work between two pieces of its text, as one line: how long, then how much of each kind, then its lines. Opened, each call and thought. */
function RunLine({ run, topic, onLink }: { run: ToolRun; topic?: string; onLink?: LinkHandler }) {
  const [open, setOpen] = useState(false);
  return (
    <div className={cx("tool-run", open && "is-open", run.working && "is-working")}>
      <button type="button" className="tool-run__line" aria-expanded={open} aria-label={run.spoken} title={run.spoken} onClick={() => setOpen(!open)}>
        <ChevronRight size={14} className={cx("tool-run__chevron", open && "is-open")} aria-hidden />
        <span className="tool-run__label">{run.label}</span>
        {run.work.map(({ kind, count }) => {
          const Icon = WORK_ICONS[kind];
          return (
            <span key={kind} className="tool-run__work num">
              <Icon size={14} className="kind" data-kind={kind} aria-hidden />
              {count}
            </span>
          );
        })}
        {(run.added > 0 || run.removed > 0) && (
          <span className="tool-run__lines num">
            <span className="is-add">+{run.added}</span> <span className="is-del">−{run.removed}</span>
          </span>
        )}
      </button>
      {open && (
        <div className="tool-run__parts">
          {run.parts.map((part, i) => (part.kind === "thinking" ? <Thinking key={`t-${i}`} text={part.text} onLink={onLink} /> : <ToolCallPart key={`${part.key ?? ""}-${i}`} text={part.text} toolKey={part.key} topic={topic} />))}
        </div>
      )}
    </div>
  );
}

/** A manager's routine team updates as one quiet line ("3 routine team updates"); opened, each message as usual. Its open state is the chat view's, by run id. */
export function RoutineRunRow({ run, open, onToggle, children }: { run: { title: string }; open: boolean; onToggle: () => void; children: React.ReactNode }) {
  return (
    <div className={cx("tool-run", "routine-run", open && "is-open")}>
      <button type="button" className="tool-run__line" aria-expanded={open} onClick={onToggle}>
        <ChevronRight size={14} className={cx("tool-run__chevron", open && "is-open")} aria-hidden />
        <span className="tool-run__label">{run.title}</span>
      </button>
      {open && children}
    </div>
  );
}

/** A shown response's ordered pieces: markdown text, expandable tool lines, and in-place live-diff cards. */
function MessageParts({
  parts,
  pacedText,
  streaming,
  topic,
  dimQuotes,
  editsLink,
  collapsed,
  cut,
  onToggle,
  onLink,
}: {
  parts: Part[];
  pacedText?: string;
  streaming?: boolean;
  topic?: string;
  dimQuotes?: boolean;
  editsLink?: string;
  collapsed: boolean;
  cut?: "start" | "end" | null;
  onToggle?: () => void;
  onLink?: LinkHandler;
}) {
  const showToolCalls = useApp((s) => s.toolCallsShown);
  const hasEdit = parts.some((p) => p.kind === "edit" && p.edit);
  /** The files of edits made one after another, as one list: at the first of them. */
  const editsAt = (at: number): LiveEdit[] => {
    const end = parts.findIndex((p, i) => i > at && p.kind !== "edit");
    return parts.slice(at, end < 0 ? undefined : end).flatMap((p) => p.edit ?? []);
  };
  return (
    <div className="message-parts">
      {parts.map((part, i) => {
        switch (part.kind) {
          case "text":
            return (
              <Markdown
                key={`text-${i}`}
                text={pacedText !== undefined && i === parts.length - 1 ? pacedText : part.text}
                dimQuotes={dimQuotes}
                cut={cut}
                collapsed={collapsed}
                onToggle={onToggle}
                onLink={onLink}
                streaming={streaming && i === parts.length - 1}
              />
            );
          case "tool":
            return showToolCalls ? (
              <ToolCallPart key={`tool-${part.key ?? ""}-${i}`} text={part.text} toolKey={part.key} topic={topic} />
            ) : null;
          case "run":
            return part.run ? <RunLine key={`run-${i}`} run={part.run} topic={topic} onLink={onLink} /> : null;
          case "thinking":
            return <Thinking key={`thinking-${i}`} text={part.text} onLink={onLink} />;
          case "edit":
            return parts[i - 1]?.kind === "edit" ? null : <LiveEdits key={`edit-${part.key ?? ""}-${i}`} edits={editsAt(i)} />;
        }
      })}
      {hasEdit && <UncommittedDiffLink link={editsLink} />}
    </div>
  );
}

/** A running turn's live commentary and reasoning, its Activity; the agent's Progress shows on its message box and as its own messages. */
function ProgressContent({ message, collapsed, cut, onToggle, onLink }: { message: Message; collapsed: boolean; cut?: "start" | "end" | null; onToggle?: () => void; onLink?: LinkHandler }) {
  return (
    <>
      {message.parts?.length ? (
        <MessageParts
          parts={message.parts}
          topic={message.topic}
          dimQuotes
          editsLink={message.editsLink}
          collapsed={collapsed}
          cut={cut}
          onToggle={onToggle}
          onLink={onLink}
        />
      ) : (
        message.text && <Markdown text={message.text} dimQuotes cut={cut} collapsed={collapsed} onToggle={onToggle} onLink={onLink} />
      )}
    </>
  );
}

function Long({ text, short, collapsed, onToggle, children }: { text: string; short?: string | null; collapsed: boolean; onToggle?: () => void; children: (text: string) => React.ReactNode }) {
  if (!onToggle || !short) return <>{children(text)}</>;
  return (
    <>
      {children(collapsed ? short : text)}
      <MoreButton expand={collapsed} onClick={onToggle}>
        {collapsed ? "Show more" : "Show less"}
      </MoreButton>
    </>
  );
}

/** Longer thinking starts as its first three lines. */
const THINKING_LINES = 3;
const THINKING_EXCERPT = 280;

/** The agent's thinking: set apart from what it says, plain, and short until clicked. */
function Thinking({ text, onLink }: { text: string; onLink?: LinkHandler }) {
  const [open, setOpen] = useState(false);
  const long = text.length > THINKING_EXCERPT || text.split("\n").length > THINKING_LINES;
  // A click anywhere on it opens or closes it, except on a link or while selecting its text.
  const toggle = (event: React.MouseEvent) => {
    if ((event.target as Element).closest("a") || window.getSelection()?.toString()) return;
    setOpen(!open);
  };
  const label = (
    <>
      <Brain size={14} className="kind" data-kind="think" aria-hidden /> Thinking
    </>
  );
  return (
    <div className={cx("thinking", long && "is-toggle")} role="group" aria-label="Thinking" onClick={long ? toggle : undefined}>
      {long ? (
        // The label is the toggle for the keyboard and screen readers.
        <button type="button" className="thinking__label" aria-expanded={open} onClick={(event) => { event.stopPropagation(); setOpen(!open); }}>
          {label}
        </button>
      ) : (
        <span className="thinking__label" aria-hidden>
          {label}
        </span>
      )}
      <p className={cx("thinking__text", long && !open && "is-clamped")}>{linkified(text, onLink)}</p>
    </div>
  );
}

function VoiceTranscript({ text, short, collapsed, onToggle }: { text: string; short?: string | null; collapsed: boolean; onToggle?: () => void }) {
  const long = !!onToggle && !!short;
  return (
    <div className="transcript" aria-label={`Transcription: ${text}`}>
      <p>{long && collapsed ? short : text}</p>
      {long && (
        <MoreButton expand={collapsed} onClick={onToggle!}>
          {collapsed ? "Show more" : "Show less"}
        </MoreButton>
      )}
    </div>
  );
}

interface ContentProps {
  message: Message;
  look?: MessageLook;
  collapsed: boolean;
  onToggle?: () => void;
  gallery: ViewerItem[];
  onLink?: LinkHandler;
  /** Holds its words alone: what came with them, a photo or a player, stays whole. */
  fold?: (words: ReactNode) => ReactNode;
}

export function MessageContent({ message, look, collapsed, onToggle, gallery, onLink, fold = (words) => words }: ContentProps) {
  const short = look?.short;
  const pages = message.blobs.filter(isPage);
  const files = message.blobs.filter((b) => !isPage(b) && !isVisual(b));
  const hasParts = message.kind === "text" && !!message.parts?.length;
  const lastPart = hasParts ? message.parts![message.parts!.length - 1] : undefined;
  const pacedSource = lastPart?.kind === "text" ? lastPart.text : message.text;
  const paced = usePacedText(message, pacedSource);
  // Each agent or task an owner message names opens that chat or task.
  const linked = (t: string) => (message.mentions?.length ? mentionLinked(t, message.mentions, onLink) : linkified(t, onLink));
  const text = () => {
    switch (message.format) {
      case "markdown":
        return <Markdown text={paced.text} cut={look?.collapse} collapsed={collapsed} onToggle={onToggle} onLink={onLink} streaming={paced.streaming} />;
      case "progress":
        return <ProgressContent message={message} collapsed={collapsed} cut={look?.collapse} onToggle={onToggle} onLink={onLink} />;
      case "styled":
        return <Long text={message.text} short={short} collapsed={collapsed} onToggle={onToggle}>{(t) => <p className="plain"><StyledText text={t} bold={message.bold} /></p>}</Long>;
      case "question":
        return questionCard(message) ? null : <Long text={message.text} short={short} collapsed={collapsed} onToggle={onToggle}>{(t) => <p className="plain">{linkified(t, onLink)}</p>}</Long>;
      default:
        // The owner writes rich text, sent as Markdown: it shows styled as written, each agent or task it names a link. What a page sent is the page's.
        // Drawn as Markdown, it cuts at its blocks.
        if (message.from === "owner" && !message.page) return <Markdown text={message.mentions?.length ? mentionMarkdown(message.text, message.mentions) : message.text} cut="start" collapsed={collapsed} onToggle={onToggle} onLink={onLink} />;
        return <Long text={message.text} short={short} collapsed={collapsed} onToggle={onToggle}>{(t) => <p className="plain">{linked(t)}</p>}</Long>;
    }
  };
  const words = (
    <>
      {message.transcript && <VoiceTranscript text={message.transcript} short={short} collapsed={collapsed} onToggle={onToggle} />}
      {hasParts ? (
        message.format === "progress" ? (
          <ProgressContent message={message} collapsed={collapsed} cut={look?.collapse} onToggle={onToggle} onLink={onLink} />
        ) : (
          <MessageParts
            parts={message.parts!}
            pacedText={lastPart?.kind === "text" ? paced.text : undefined}
            streaming={paced.streaming}
            topic={message.topic}
            editsLink={message.editsLink}
            collapsed={collapsed}
            cut={look?.collapse}
            onToggle={onToggle}
            onLink={onLink}
          />
        )
      ) : (
        <>
          {message.text && (message.kind === "text" ? text() : <p className="plain">{linked(message.text)}</p>)}
          {message.edits?.length ? <LiveEdits edits={message.edits} link={message.editsLink} /> : null}
        </>
      )}
    </>
  );
  return (
    <div className="content">
      {(message.kind === "image" || message.kind === "video" || message.kind === "album") && <ImageGrid blobs={message.blobs} gallery={gallery} message={message} />}
      {(message.kind === "speech" || message.kind === "voice") && message.blobs[0] && <AudioBubble blob={message.blobs[0]} owner={message.from === "owner"} />}
      {message.kind === "audio" && message.blobs[0] && <AudioFile blob={message.blobs[0]} topic={message.topic} />}
      {message.kind === "document" && message.blobs[0] && !isPage(message.blobs[0]) && <DocumentBubble blob={message.blobs[0]} />}
      {message.kind === "album" && files.map((b, i) => <DocumentBubble key={`${i}-${b.id}`} blob={b} />)}
      {message.from === "owner" && message.delivery === "sending" && <UploadProgress message={message} />}
      {message.text || message.transcript || hasParts || message.edits?.length ? fold(words) : null}
      {/* A history copy of a reply carries its photos and videos under its text. */}
      {message.kind === "text" && message.blobs.some(isVisual) && <ImageGrid blobs={message.blobs} gallery={gallery} message={message} />}
      {/* The owner's marks, drawn over the media they mark, then their notes. */}
      {message.marks?.length ? <MarkedReply message={message} /> : null}
      {message.pageMarks?.length ? <PageMarksReply message={message} /> : null}
      {/* A history copy of a reply carries its audio files. */}
      {message.kind === "text" && message.blobs.filter((b) => b.mime.startsWith("audio/")).map((b) => <AudioFile key={b.id} blob={b} topic={message.topic} />)}
      {/* And its documents. */}
      {message.kind === "text" && files.filter((b) => !b.mime.startsWith("audio/") && b.mime !== "text/vtt").map((b) => <DocumentBubble key={b.id} blob={b} />)}
      {pages.map((b) => (
        <PageCard key={b.id} blob={b} topic={message.topic} />
      ))}
    </div>
  );
}

/** An agent's alert: a bell, which plays its sound again, its text, and in the root chat what sounded it. */
function AlertBubble({ message, sound, onLink, highlighted }: { message: Message; sound: AlertSound; onLink?: LinkHandler; highlighted?: boolean }) {
  const source = sourceLabel(message);
  return (
    <div className={cx("bubble card alert-card", `alert-tint--${sound}`, highlighted && "is-found")} role="group" aria-label="Alert">
      <button type="button" className="icon-button alert-card__bell" onClick={() => store.alerts.play(sound)} aria-label={`Play the ${alertLabel(sound).toLowerCase()} again`} title={`${alertLabel(sound)}: play again`}>
        <BellRing size={16} aria-hidden />
      </button>
      <div className="alert-card__body">
        <span className="alert-card__label">
          Alert{" "}
          <time className="num" dateTime={new Date(message.ts).toISOString()}>
            {formatTime(new Date(message.ts))}
          </time>
        </span>
        <p className="plain">{linkified(message.text, onLink)}</p>
        {source && <span className="alert-source">{source}</span>}
      </div>
    </div>
  );
}

const ORIGIN_ICONS: Record<Origin["kind"], typeof Bot> = { worker: UsersRound, agent: Bot, schedule: CalendarClock, dictation: Mic, person: User, plugin: Puzzle, process: Terminal };

/**
 * A prompt someone else sent in the owner's place: a card labeled with its sender,
 * whose name opens the sender's chat, its words a few lines tall until opened.
 * In a group it is `writer`'s, whom the group names.
 */
function OriginCard({ message, origin, writer, onLink, gallery, highlighted, preview }: { message: Message; origin: Origin; writer?: Writer | null; onLink: LinkHandler; gallery: ViewerItem[]; highlighted?: boolean; preview?: boolean }) {
  // Origin cards start closed, so the collapsed list records those opened.
  const open = useApp((s) => s.collapsed.includes(message.id));
  const body = useRef<HTMLDivElement>(null);
  const [overflows, setOverflows] = useState(false);
  useLayoutEffect(() => {
    const el = body.current;
    if (!el) return;
    const measure = () => setOverflows(el.scrollHeight > el.clientHeight + 1);
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  }, [message.text, message.transcript, open]);
  const { lead, name } = originLabel(writer ? { ...origin, name: writer.name } : origin);
  const Icon = ORIGIN_ICONS[origin.kind];
  const label = originTitle(writer ? { ...origin, name: writer.name } : origin);
  return (
    <div className={cx("bubble bubble--origin", highlighted && "is-found")} role="group" aria-label={label}>
      <span className="origin__label">
        <Icon size={12} aria-hidden />
        {lead}
        {name &&
          (origin.topic && !preview ? (
            <a className="origin__name" href={`#/topic/${encodeURIComponent(origin.topic)}`}>
              {name}
            </a>
          ) : (
            <span className="origin__name">{name}</span>
          ))}
      </span>
      <MessageContent
        message={message}
        collapsed={false}
        gallery={gallery}
        onLink={onLink}
        fold={(words) => (
          <>
            <div ref={body} className={cx("origin__body", !open && "is-clamped", !open && overflows && "is-faded")}>
              {words}
            </div>
            {!preview && (open || overflows) && (
              <MoreButton expand={!open} onClick={() => store.toggleCollapsed(message.id)}>
                {open ? "Show less" : "Show more"}
              </MoreButton>
            )}
          </>
        )}
      />
    </div>
  );
}

/** Copy link for each web link: one entry, or a list when there are several. */
function copyLinks(urls: string[]): MenuItem[] {
  const copy = (url: string) => {
    navigator.clipboard?.writeText(url);
    store.showToast("Link copied");
  };
  if (urls.length === 1) return [{ label: "Copy link", icon: <Link size={15} />, onSelect: () => copy(urls[0]) }];
  if (urls.length > 1) return [{ label: "Copy link", icon: <Link size={15} />, items: urls.map((url) => ({ label: url, onSelect: () => copy(url) })) }];
  return [];
}

/**
 * A note between the people of a shared chat: headed by who wrote it to whom, its text
 * as an owner's, and its time; never the owner's band, delivery, or a reply's card.
 */
function NoteCard({ message, note, gallery, onLink, highlighted }: { message: Message; note: Note; gallery: ViewerItem[]; onLink: LinkHandler; highlighted?: boolean }) {
  const heading = noteHeading(note);
  return (
    <div className={cx("bubble bubble--note", noteForMe(note) && "is-for-me", highlighted && "is-found")} role="group" aria-label={`Note, ${heading}`}>
      <span className="note__head">
        <UsersRound size={12} aria-hidden />
        <span className="note__heading">{heading}</span>
        <time className="note__time" dateTime={new Date(message.ts).toISOString()}>
          {formatTime(new Date(message.ts))}
        </time>
      </span>
      <MessageContent message={message} collapsed={false} gallery={gallery} onLink={onLink} />
    </div>
  );
}

export const MessageRow = memo(function MessageRow({
  message,
  look,
  waiting = false,
  gallery,
  highlighted,
  referenced,
  onReply: replyTo,
  onRead,
  onJump,
  preview,
  shared,
}: {
  message: Message;
  /** How it draws, as the kit decides it with the chat's rows. */
  look: MessageLook;
  /** The chat's newest question still waiting for an answer: it takes the digits and Ctrl+Enter. */
  waiting?: boolean;
  gallery: ViewerItem[];
  highlighted?: boolean;
  /** The reply a reference just opened, highlighted a moment. */
  referenced?: boolean;
  onReply?: (m: Message) => void;
  onRead?: (m: Message) => void;
  onJump?: (id: string) => void;
  preview?: boolean;
  /** The chat's share, in another person's chat: approvals stay the sharer's. */
  shared?: SharedFrom;
}) {
  const collapsed = useApp((s) => s.collapsed.includes(message.id));
  // A note is between people: nothing in it answers the agent.
  const note = message.note;
  // A chat whose agent is out of reach is read-only: its questions and approvals take no answer here,
  // and nothing in it is replied to.
  const readOnly = useApp((s) => !!message.topic && outOfReach(s.state.topics[message.topic], s.endpoints));
  const onReply = note || readOnly ? undefined : replyTo;
  const speaking = useApp((s) => s.speaker.current?.id === message.id);
  const loading = useApp((s) => s.speaker.current?.id === message.id && s.speaker.loading);
  const paused = useApp((s) => s.speaker.paused);
  const menu = useMenu();
  /** Its menu's Send again asks first, as it may run twice. */
  const [asking, setAsking] = useState(false);
  /** The row its menu stays with while replies move it. */
  const rowRef = useRef<HTMLDivElement>(null);
  // A dropped prompt is sent again, as a new message, only while the chat takes one.
  const resendable = useApp((s) => message.receipt === "dropped" && (!!message.resendText || !!message.marks?.length) && takesPrompt(s, message.topic));
  // A prompt someone else sent is not the owner's: no band, delivery, receipt, or Resend.
  const origin = message.from === "owner" ? message.origin : undefined;
  const owner = !!message.isOwn;
  const card = message.format === "question" ? questionCard(message) : undefined;
  const approval = cardOf(message.approval, message.always, message.denyWords);
  const buttons = showsButtons(message, shared) && !readOnly;
  const imagesOnly = (message.kind === "image" || message.kind === "video" || message.kind === "album") && !message.text && message.blobs.every(isVisual);
  const canListen = !!message.mayBeSpoken;
  // Read aloud as the chat shows it: without its tool lines while the chat hides them.
  const listen = () => store.speaker.speak(message, chat.spokenText(store.state, message, store.toolCallsShown), chat.narrationText(store.state, message));
  // Asks for the whole chat's media: only once its menu opens.
  const markable = menu.at ? message.blobs.find((b) => markableItems(message.topic, b.id))?.id : undefined;
  const toggle = preview ? undefined : () => store.toggleCollapsed(message.id);
  const inert = preview || !!message.writing;
  const onLink: LinkHandler = (href) => {
    // `@Photo N` is the message's own Nth attachment: the viewer opens on it.
    const photo = photoLink(href);
    if (photo !== undefined) {
      const blob = message.blobs[photo - 1];
      if (blob && isVisual(blob)) {
        const items = gallery.some((i) => i.id === blob.id) ? gallery : message.blobs.filter(isVisual).map((b) => ({ id: b.id, blob: b, message: message.id, topic: message.topic }));
        openMedia({ items, start: blob.id });
      }
      return true;
    }
    // A reference opens the chat or reply it names, here, as does this client's own link to one.
    if (isReference(href)) {
      store.openReference(href, message.refs);
      return true;
    }
    const web = /^https?:/i.test(href) ? URL.parse(href) : null;
    const linked = web && store.isOwnOrigin(web.origin) ? linkedReference(web.search) : undefined;
    if (linked) {
      void store.openReferenced(linked);
      return true;
    }
    // A link of the web app says which server it is about: this page's own opens here, too.
    const at = web ? serverLink(web.hash) : undefined;
    const route = at && store.ownRoute(at);
    const named = route ? /^#\/conversation\/([0-9a-f]{32})(?:\/reply\/([0-9a-f]{16}))?$/.exec(route) : undefined;
    if (named) {
      void store.openReferenced({ hash: named[1], anchor: named[2] });
      return true;
    }
    // A page link, `file://` or to this server, opens the page the reply carries, else a web
    // link the page it names. Other local paths go nowhere, and other servers' links are not ours.
    const target = pageLinkTarget(href);
    if (!target) {
      // A page's route opens it from this chat, whichever one it names.
      const view = route ? parseRoute(route) : undefined;
      if (view?.kind === "page_view") void store.openPageLink(view.page, { topic: message.topic, href, preview: view.preview });
      else if (route) location.hash = route;
      return !!route || href.startsWith("file:");
    }
    if (target.web && !(at ? route : target.origin && store.isOwnOrigin(target.origin))) return false;
    const page = message.blobs.find((b) => isPage(b) && (pageName(b) === target.name || (!target.web && !b.fileName)));
    if (page) {
      window.dispatchEvent(new CustomEvent("vendetta-open-page", { detail: page.id }));
      return true;
    }
    if (target.web) {
      void store.openPageLink(target.name, { topic: message.topic, href });
      return true;
    }
    return true;
  };

  const items: MenuItem[] = [
    ...(note ? [] : [{ label: "Reply", icon: <CornerUpLeft size={15} />, onSelect: () => onReply?.(message), disabled: !onReply }]),
    ...(canListen ? [{ label: "Listen", icon: <Volume2 size={15} />, onSelect: listen }] : []),
    ...(message.text
      ? [
          { label: "Open in reader", icon: <ScrollText size={15} />, onSelect: () => onRead?.(message), disabled: !onRead },
          { label: "Copy text", icon: <Copy size={15} />, onSelect: () => navigator.clipboard?.writeText(message.text) },
        ]
      : []),
    ...copyLinks(message.links ?? []),
    ...(message.text && canShare() ? [{ label: "Share", icon: <Share size={15} />, onSelect: () => shareText(message.text) }] : []),
    ...(owner && resendable && message.delivery !== "failed" && message.delivery !== "rejected" ? [{ label: "Resend", icon: <RotateCw size={15} />, onSelect: () => resendDropped(message) }] : []),
    // An agent's photos, videos, and sounds: the reply they came in opens in Marks.
    // The owner's own videos too, as Vendetta keeps them like an agent's.
    ...((!owner || message.blobs.some(isVideo)) && !preview && markable ? [{ label: "Mark", icon: <Highlighter size={15} />, onSelect: () => openMarks(message.topic, markable) }] : []),
    ...(chat.isHeld(message) ? [separator, { label: "Cancel", icon: <Trash2 size={15} />, danger: true, onSelect: () => store.discard(message) }] : []),
    ...(message.delivery === "failed" && !message.offersSendAgain
      ? [separator, { label: "Discard", icon: <Trash2 size={15} />, danger: true, onSelect: () => store.discard(message) }]
      : message.delivery === "failed"
      ? [separator, { label: "Send again", icon: <RotateCw size={15} />, onSelect: () => store.resend(message) }, { label: "Discard", icon: <Trash2 size={15} />, danger: true, onSelect: () => store.discard(message) }]
      : message.offersSendAgain
        ? [separator, { label: "Send again", icon: <RotateCw size={15} />, onSelect: () => store.resend(message) }]
        : []),
  ];

  const { first: firstInRun, last: lastInRun } = look;
  let bubble = null;
  switch (look.kind) {
    case "note":
      if (note) bubble = <NoteCard message={message} note={note} gallery={gallery} onLink={onLink} highlighted={highlighted} />;
      break;
    case "origin":
      if (origin) bubble = <OriginCard message={message} origin={origin} writer={look.writer} onLink={onLink} gallery={gallery} highlighted={highlighted} preview={preview} />;
      break;
    case "thinking":
      bubble = <Thinking text={message.text} onLink={onLink} />;
      break;
    case "timer":
      if (message.timer) bubble = <TimerCard message={message} timer={message.timer} highlighted={highlighted} />;
      break;
    case "alert":
      if (message.alert) bubble = <AlertBubble message={message} sound={message.alert} onLink={onLink} highlighted={highlighted} />;
      break;
    // The answer the agent took is a card; a question that takes no more answers a quiet line, never its text.
    case "answered":
      if (message.answered) bubble = <AnsweredCard answered={message.answered} pages={preview ? undefined : message.questionAsked} highlighted={highlighted} receipt={look.receipt ?? message.questionReceipt} />;
      break;
    case "resolved":
      bubble = <ResolvedQuestion message={message} highlighted={highlighted} />;
      break;
    case "progressCard":
      if (message.progress && message.topic) bubble = <ProgressCard progress={message.progress} topic={message.topic} highlighted={highlighted} />;
      break;
    case "progressUpdate":
      if (message.progressUpdate) bubble = <ProgressUpdateLine update={message.progressUpdate} highlighted={highlighted} />;
      break;
    case "secret":
      if (message.secret) bubble = <SecretCard card={message.secret} message={message} readOnly={readOnly} />;
      break;
    case "approval":
      if (approval) bubble = <ApprovalCard card={approval} message={message} buttons={buttons} />;
      break;
  }
  if (look.kind === "bubble" && !card) {
    const content = <MessageContent message={message} look={look} collapsed={collapsed} onToggle={toggle} gallery={gallery} onLink={onLink} />;
    bubble = imagesOnly ? (
      <div className="bubble bubble--bare">{content}</div>
    ) : (
      <div className={cx("bubble", owner ? "bubble--owner" : "bubble--agent", message.format === "progress" && "bubble--progress", lastInRun && "has-tail", !firstInRun && "is-cont", highlighted && "is-found")}>{content}</div>
    );
  }

  return (
    <div
      ref={rowRef}
      className={cx("message", note ? "message--note" : origin ? "message--origin" : owner ? "message--owner" : "message--agent", message.thought && "message--thinking", firstInRun && "is-first", highlighted && "is-found", referenced && "is-referenced")}
      data-message={message.id}
      onPointerDown={(event) => {
        // A press held on a touch screen opens the menu, as a long press does on iOS: Safari sends no contextmenu for one.
        if (!inert && event.pointerType === "touch" && !(event.target as HTMLElement).closest("a[href]")) menu.fromHold(event);
      }}
      onContextMenu={(event) => {
        // A held or right-clicked link gets the browser's own menu for that link.
        if (!inert && !(event.target as HTMLElement).closest("a[href]")) menu.fromContext(event);
      }}
    >
      <div className="message__stack">
        {look.writer && look.kind !== "origin" && <WriterLine writer={look.writer} />}
        {look.quote !== null && <ReplyQuote text={look.quote} from={look.quoteFrom} onClick={onJump && message.replyTo ? () => onJump(message.replyTo!) : undefined} />}
        {look.quote === null && message.progressItem && <ProgressItemQuote item={message.progressItem} />}
        {owner && message.page && (
          <span className="from-page">
            <AppWindow size={12} aria-hidden /> from {message.page}
          </span>
        )}
        {bubble}
        {look.marks?.map((mark) => (
          <p key={mark} className="row-mark">
            {mark}
          </p>
        ))}
        {message.buttons.length > 0 && !approval && !message.secret && (card ? <QuestionCard card={card} message={message} buttons={buttons} onReply={onReply} latest={waiting} look={look} /> : !readOnly && <ChoiceButtons message={message} />)}
        {message.replyPrompt && onReply && (
          <button type="button" className="btn btn--secondary btn--sm reply-prompt" onClick={() => onReply(message)}>
            <CornerUpLeft size={14} aria-hidden /> Reply
          </button>
        )}
        {/* A prompt that did not get through says so even within a run. An alert and a timer say their time themselves. */}
        {look.footer && look.kind !== "alert" && look.kind !== "timer" && (
          <div className="message__meta">
            {message.history && <History size={12} aria-label="From the transcript" />}
            {look.edited && <span>edited</span>}
            <time className="num" dateTime={new Date(message.ts).toISOString()}>
              {formatTime(new Date(message.ts))}
            </time>
            {owner && <DeliveryMark message={message} />}
          </div>
        )}
      </div>
      {speaking && (
        <span className="message__listening" aria-label={loading ? "Preparing to read aloud" : "Reading aloud"} role="status">
          {loading ? <Loader2 className="spin" size={14} aria-hidden /> : <span className={cx("eq", paused && "is-paused")} aria-hidden><span /><span /><span /></span>}
        </span>
      )}
      {!inert && (
        <div className="message__actions">
          {onReply && (
            <button type="button" className="icon-button" onClick={() => onReply(message)} aria-label="Reply" title="Reply">
              <CornerUpLeft size={15} />
            </button>
          )}
          {canListen && (
            <button type="button" className="icon-button" onClick={listen} aria-label="Listen" title="Listen">
              <Volume2 size={15} />
            </button>
          )}
          <button type="button" className="icon-button" onClick={menu.fromButton} aria-label="More actions" title="More" aria-haspopup="menu">
            <MoreHorizontal size={15} />
          </button>
        </div>
      )}
      {menu.at && <Menu items={items} at={menu.at} onClose={menu.close} anchor={rowRef} />}
      {asking && <SendAgain message={message} onClose={() => setAsking(false)} />}
    </div>
  );
});
