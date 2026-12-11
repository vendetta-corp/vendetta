// One message in a chat: its bubble, media, question card, and actions.
import { AlertCircle, AppWindow, Highlighter, BellRing, Bot, Brain, CalendarClock, Clock, Mic, UsersRound, Link, Loader2, Check, CheckCheck, CircleCheck, CircleX, Copy, CornerUpLeft, History, MoreHorizontal, RotateCw, ScrollText, Share, Trash2, User, Volume2, Puzzle, Terminal } from "lucide-react";
import { memo, useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { type AlertSound, alertLabel } from "../kit/alerts";
import { type Blob, type Message, type Origin, isFinal, originLabel, originTitle, senderName, sourceLabel, takesInput, unreachableWorker } from "../kit/models";
import { isVideo, isVisual } from "../kit/media";
import { noteForMe, noteHeading, photoLink } from "../kit/mentions";
import type { Note, SharedFrom } from "../kit/wire";
import { type ViewerItem, openMedia } from "../model/viewer";
import { pageLinkTarget, pageName } from "../kit/pages";
import { isReference, linkedReference } from "../kit/references";
import { isResolvedMenu, questionCard, showsButtons } from "../kit/question";
import { formatTime } from "../kit/time";
import { UNCONFIRMED, store, useApp } from "../model/store";
import * as chat from "../kit/chatState";
import { type MenuItem, Button, Dialog, Menu, cx, separator, useMenu } from "./common";
import { type LinkHandler, linkified, Markdown, mentionLinked, mentionMarkdown, MoreButton, StyledText } from "./Markdown";
import { AudioBubble, AudioFile, DocumentBubble, ImageGrid, UploadProgress } from "./Media";
import { MarkedReply } from "./MarkedReply";
import { PageMarksReply } from "./PageMarksReply";
import { resendMarked } from "./markResend";
import { markableItems, openMarks } from "./MarkEditor";
import { PageCard } from "./Pages";
import { TimerCard } from "./Timer";
import { AnsweredCard, ChoiceButtons, QuestionCard, ResolvedQuestion } from "./QuestionCard";
import { ApprovalCard } from "./ApprovalCard";
import { SecretCard } from "./SecretCard";
import { ProgressCard, ProgressItemQuote, ProgressUpdateLine } from "./Progress";
import { type GroupPlace, cardOf } from "../kit/approval";
import { canShare, shareText } from "./share";

/** Collapsed long messages show about this much; they start expanded. */
export const EXCERPT = 1200;
const PROGRESS_EXCERPT = 500;

function isPage(blob: Blob) {
  return blob.mime === "text/html";
}

/** A dropped prompt again, as a new message: a marked one whole, with its pictures and clips. */
function resendDropped(message: Message) {
  if (message.marks?.length) void resendMarked(message);
  else store.send(message.resendText ?? "", message.topic);
}

/** What the agent did with a prompt Vendetta accepted: waiting, read, dropped (with Resend while the chat takes input), or cancelled. */
function ReceiptMark({ message }: { message: Message }) {
  const open = useApp((s) => takesPrompt(s, message.topic));
  switch (message.receipt) {
    case "waiting":
      return (
        <>
          <span className="receipt" title="Vendetta has it; the agent has not read it yet">
            <Clock size={12} aria-hidden /> Waiting
          </span>
          <SendNow message={message} />
          {message.cancellable && <CancelWaiting message={message} />}
        </>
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

/**
 * Send now, beside a waiting prompt while its agent runs a turn: the turn
 * stops and what waits goes next. Only for a harness whose interrupt sends
 * them (`delivers_now`); the others take it at their next step.
 */
function SendNow({ message }: { message: Message }) {
  const shown = useApp((s) => {
    const topic = message.topic;
    if (!topic || s.state.topics[topic]?.state !== "running" || s.link.kind !== "online") return false;
    const provider = s.history?.find((e) => e.topic === topic)?.provider;
    return !!provider && !!s.harnesses.find((h) => h.id === provider)?.capabilities.includes("delivers_now");
  });
  const [pressed, setPressed] = useState(false);
  if (!shown) return null;
  return (
    <button
      type="button"
      className="receipt__resend"
      disabled={pressed}
      title="Stop the agent's turn so this message goes now"
      onClick={() => {
        setPressed(true);
        if (!store.press({ text: "Send now", data: SEND_NOW }, message)) setPressed(false);
      }}
    >
      Send now
    </button>
  );
}

/** The press that takes a waiting prompt back before the agent has it. */
export const CANCEL_WAITING = "n:cancel";

/** Cancel, beside a waiting prompt Vendetta can still keep from the agent: it is never sent. */
function CancelWaiting({ message }: { message: Message }) {
  const [pressed, setPressed] = useState(false);
  return (
    <button
      type="button"
      className="receipt__resend"
      disabled={pressed}
      title="Takes it back; it is never sent"
      aria-label="Cancel this message"
      data-testid="cancel-waiting"
      onClick={() => {
        setPressed(true);
        if (!store.press({ text: "Cancel", data: CANCEL_WAITING }, message)) setPressed(false);
      }}
    >
      Cancel
    </button>
  );
}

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
  const simple = useApp((s) => s.simple);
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
  // Simple says why at once, in the worker's words.
  if (simple && !voice) {
    return (
      <span className="failed-mark is-refused refused__inline" role="status" aria-label={`Not sent: ${message.reason?.trim() || REFUSED}`}>
        <CircleX size={13} aria-hidden />
        <span>Not sent: {message.reason?.trim() || REFUSED}</span>
      </span>
    );
  }
  return (
    <span className="refused" ref={ref} onDoubleClick={(event) => event.stopPropagation()}>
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
  const unconfirmed = message.error === UNCONFIRMED;
  const [confirming, setConfirming] = useState(false);
  return (
    <>
      <button
        type="button"
        className="failed-mark"
        onClick={() => (unconfirmed ? setConfirming(true) : store.resend(message))}
        title={unconfirmed ? "Asks to send it again or discard it" : "Send again"}
        aria-haspopup={unconfirmed ? "dialog" : undefined}
      >
        <AlertCircle size={13} aria-hidden />
        {message.error ?? "Not sent"}
        <span className="failed-mark__retry">Retry</span>
      </button>
      {confirming && (
        // Its clicks stay its own, not the row's or the card's it shows over.
        <span hidden onClick={(event) => event.stopPropagation()} onContextMenu={(event) => event.stopPropagation()}>
          <Dialog
            title="Send this again?"
            onClose={() => setConfirming(false)}
            className="dialog--confirm"
            footer={
              <>
                <Button
                  variant="danger"
                  onClick={() => {
                    setConfirming(false);
                    store.discard(message);
                  }}
                >
                  Discard
                </Button>
                <Button
                  variant="primary"
                  onClick={() => {
                    setConfirming(false);
                    void store.resend(message);
                  }}
                >
                  Send Again
                </Button>
              </>
            }
          >
            <p className="muted">The connection dropped before Vendetta confirmed it. Sending it again is safe: if Vendetta already has it, it runs once.</p>
          </Dialog>
        </span>
      )}
    </>
  );
}

export function ReplyQuote({ message, onClick }: { message: Message; onClick?: () => void }) {
  const short = useApp((s) => chat.preview(s.state, message)) || "Message";
  return (
    <button type="button" className="reply-quote" onClick={onClick} disabled={!onClick}>
      <span className="reply-quote__who">{senderName(message)}</span>
      <span className="reply-quote__text">{short}</span>
    </button>
  );
}

/** A running turn's live commentary and reasoning, its Activity; the agent's Progress shows above the composer and as its own messages. */
function ProgressContent({ message, active, collapsed, onToggle, onLink }: { message: Message; active: boolean; collapsed: boolean; onToggle?: () => void; onLink?: LinkHandler }) {
  return (
    <div className="progress">
      <span className={cx("progress__label", active && "is-active")}>{active ? "Working" : "Activity"}</span>
      {message.text && <Markdown text={message.text} dimQuotes limit={PROGRESS_EXCERPT} tail collapsed={collapsed} onToggle={onToggle} onLink={onLink} />}
    </div>
  );
}

function Long({ text, collapsed, onToggle, children }: { text: string; collapsed: boolean; onToggle?: () => void; children: (text: string) => React.ReactNode }) {
  if (!onToggle || text.length <= EXCERPT + 200) return <>{children(text)}</>;
  return (
    <>
      {children(collapsed ? text.slice(0, EXCERPT) + "…" : text)}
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
      <Brain size={13} /> Thinking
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

function VoiceTranscript({ text, collapsed, onToggle }: { text: string; collapsed: boolean; onToggle?: () => void }) {
  const long = !!onToggle && text.length > 340;
  return (
    <div className="transcript" aria-label={`Transcription: ${text}`}>
      <p>{long && collapsed ? text.slice(0, 280) + "…" : text}</p>
      {long && (
        <MoreButton expand={collapsed} onClick={onToggle!}>
          {collapsed ? "Show more" : "Show less"}
        </MoreButton>
      )}
    </div>
  );
}

export function MessageContent({ message, active, collapsed, onToggle, gallery, onLink }: { message: Message; active: boolean; collapsed: boolean; onToggle?: () => void; gallery: ViewerItem[]; onLink?: LinkHandler }) {
  const pages = message.blobs.filter(isPage);
  const files = message.blobs.filter((b) => !isPage(b) && !isVisual(b));
  // Each agent or task an owner message names opens that chat or task.
  const linked = (t: string) => (message.mentions?.length ? mentionLinked(t, message.mentions, onLink) : linkified(t, onLink));
  const text = () => {
    switch (message.format) {
      case "markdown":
        return <Markdown text={message.text} limit={EXCERPT} collapsed={collapsed} onToggle={onToggle} onLink={onLink} />;
      case "progress":
        return <ProgressContent message={message} active={active} collapsed={collapsed} onToggle={onToggle} onLink={onLink} />;
      case "styled":
        return <Long text={message.text} collapsed={collapsed} onToggle={onToggle}>{(t) => <p className="plain"><StyledText text={t} bold={message.bold} /></p>}</Long>;
      case "question":
        return questionCard(message) ? null : <Long text={message.text} collapsed={collapsed} onToggle={onToggle}>{(t) => <p className="plain">{linkified(t, onLink)}</p>}</Long>;
      default:
        // The owner writes rich text, sent as Markdown: it shows styled as written, each agent or task it names a link. What a page sent is the page's.
        if (message.from === "owner" && !message.page) return <Markdown text={message.mentions?.length ? mentionMarkdown(message.text, message.mentions) : message.text} limit={EXCERPT} collapsed={collapsed} onToggle={onToggle} onLink={onLink} />;
        return <Long text={message.text} collapsed={collapsed} onToggle={onToggle}>{(t) => <p className="plain">{linked(t)}</p>}</Long>;
    }
  };
  return (
    <div className="content">
      {(message.kind === "image" || message.kind === "video" || message.kind === "album") && <ImageGrid blobs={message.blobs} gallery={gallery} message={message} />}
      {(message.kind === "speech" || message.kind === "voice") && message.blobs[0] && <AudioBubble blob={message.blobs[0]} owner={message.from === "owner"} />}
      {message.kind === "audio" && message.blobs[0] && <AudioFile blob={message.blobs[0]} topic={message.topic} />}
      {message.transcript && <VoiceTranscript text={message.transcript} collapsed={collapsed} onToggle={onToggle} />}
      {message.kind === "document" && message.blobs[0] && !isPage(message.blobs[0]) && <DocumentBubble blob={message.blobs[0]} />}
      {message.kind === "album" && files.map((b, i) => <DocumentBubble key={`${i}-${b.id}`} blob={b} />)}
      {message.from === "owner" && message.delivery === "sending" && <UploadProgress message={message} />}
      {message.text && (message.kind === "text" ? text() : <p className="plain">{linked(message.text)}</p>)}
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
    <div className={cx("bubble bubble--agent bubble--alert", highlighted && "is-found")} role="group" aria-label="Alert">
      <button type="button" className="alert-bubble__bell" onClick={() => store.alerts.play(sound)} aria-label={`Play the ${alertLabel(sound).toLowerCase()} again`} title={`${alertLabel(sound)}: play again`}>
        <BellRing size={17} aria-hidden />
      </button>
      <div className="alert-bubble__body">
        <span className="alert-bubble__label">Alert</span>
        <p className="plain">{linkified(message.text, onLink)}</p>
        {source && <span className="alert-source">{source}</span>}
      </div>
    </div>
  );
}

const ORIGIN_ICONS: Record<Origin["kind"], typeof Bot> = { worker: UsersRound, agent: Bot, schedule: CalendarClock, dictation: Mic, person: User, plugin: Puzzle, process: Terminal };

/**
 * A prompt someone else sent in the owner's place: a card labeled with its sender,
 * whose name opens the sender's chat, a few lines tall until opened.
 */
function OriginCard({ message, origin, onLink, gallery, highlighted, preview }: { message: Message; origin: Origin; onLink: LinkHandler; gallery: ViewerItem[]; highlighted?: boolean; preview?: boolean }) {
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
  }, [message.text, open]);
  const { lead, name } = originLabel(origin);
  const Icon = ORIGIN_ICONS[origin.kind];
  const label = originTitle(origin);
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
      <div ref={body} className={cx("origin__body", !open && "is-clamped", !open && overflows && "is-faded")}>
        <MessageContent message={message} active={false} collapsed={false} gallery={gallery} onLink={onLink} />
      </div>
      {!preview && (open || overflows) && (
        <MoreButton expand={!open} onClick={() => store.toggleCollapsed(message.id)}>
          {open ? "Show less" : "Show more"}
        </MoreButton>
      )}
    </div>
  );
}

/** Copy Link for each web link: one entry, or a list when there are several. */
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
      <MessageContent message={message} active={false} collapsed={false} gallery={gallery} onLink={onLink} />
    </div>
  );
}

export const MessageRow = memo(function MessageRow({
  message,
  target,
  latest,
  running,
  lastInRun,
  firstInRun,
  gallery,
  highlighted,
  referenced,
  onReply: replyTo,
  onRead,
  onJump,
  preview,
  place = "none",
  shared,
}: {
  message: Message;
  target?: Message;
  latest: boolean;
  running: boolean;
  lastInRun: boolean;
  firstInRun: boolean;
  gallery: ViewerItem[];
  highlighted?: boolean;
  /** The reply a reference just opened, highlighted a moment. */
  referenced?: boolean;
  onReply?: (m: Message) => void;
  onRead?: (m: Message) => void;
  onJump?: (id: string) => void;
  preview?: boolean;
  /** Where a permission dialog sits among the approvals next to it. */
  place?: GroupPlace;
  /** The chat's share, in another person's chat: approvals stay the sharer's. */
  shared?: SharedFrom;
}) {
  const collapsed = useApp((s) => s.collapsed.includes(message.id));
  // A note is between people: nothing in it answers the agent.
  const note = message.note;
  // Another worker's chat out of reach is read-only: its questions and approvals take no answer here,
  // and nothing in it is replied to.
  const readOnly = useApp((s) => !!message.topic && !!unreachableWorker(s.state.topics[message.topic], s.endpoints));
  const onReply = note || readOnly ? undefined : replyTo;
  const speaking = useApp((s) => s.speaker.current?.id === message.id);
  const loading = useApp((s) => s.speaker.current?.id === message.id && s.speaker.loading);
  const paused = useApp((s) => s.speaker.paused);
  const menu = useMenu();
  /** The row its menu stays with while replies move it. */
  const rowRef = useRef<HTMLDivElement>(null);
  // A dropped prompt is sent again, as a new message, only while the chat takes one.
  const resendable = useApp((s) => message.receipt === "dropped" && (!!message.resendText || !!message.marks?.length) && takesPrompt(s, message.topic));
  // A prompt someone else sent is not the owner's: no band, delivery, receipt, or Resend.
  const origin = message.from === "owner" ? message.origin : undefined;
  const owner = !!message.isOwn;
  const card = message.format === "question" ? questionCard(message) : undefined;
  const approval = owner ? undefined : cardOf(message.approval);
  const buttons = showsButtons(message, shared) && !readOnly;
  const imagesOnly = (message.kind === "image" || message.kind === "video" || message.kind === "album") && !message.text && message.blobs.every(isVisual);
  const canListen = !!message.mayBeSpoken;
  // Read aloud as the chat shows it: without its tool lines while the chat hides them.
  const listen = () => store.speaker.speak(message, chat.spokenText(store.state, message, store.showToolCalls && !store.simple));
  const markable = message.blobs.find((b) => markableItems(message.topic, b.id))?.id;
  const toggle = preview ? undefined : () => store.toggleCollapsed(message.id);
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
    // A page link, `file://` or `?page=`, opens the page the reply carries;
    // a web link to Vendetta opens the page it names. Other local paths go nowhere.
    const target = pageLinkTarget(href);
    if (!target) return href.startsWith("file:");
    const page = message.blobs.find((b) => isPage(b) && (pageName(b) === target.name || (!target.web && !b.fileName)));
    if (page) {
      window.dispatchEvent(new CustomEvent("vendetta-open-page", { detail: page.id }));
      return true;
    }
    if (target.web && target.origin && store.isOwnOrigin(target.origin)) {
      void store.openPageLink(target.name);
      return true;
    }
    return !target.web;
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
    ...(message.delivery === "failed" && !message.offersSendAgain
      ? [separator, { label: "Discard", icon: <Trash2 size={15} />, danger: true, onSelect: () => store.discard(message) }]
      : message.delivery === "failed"
      ? [separator, { label: "Send again", icon: <RotateCw size={15} />, onSelect: () => store.resend(message) }, { label: "Discard", icon: <Trash2 size={15} />, danger: true, onSelect: () => store.discard(message) }]
      : message.offersSendAgain
        ? [separator, { label: "Send again", icon: <RotateCw size={15} />, onSelect: () => store.resend(message) }]
        : []),
  ];

  let bubble = null;
  if (note) bubble = <NoteCard message={message} note={note} gallery={gallery} onLink={onLink} highlighted={highlighted} />;
  else if (origin) bubble = <OriginCard message={message} origin={origin} onLink={onLink} gallery={gallery} highlighted={highlighted} preview={preview} />;
  else if (message.thought) bubble = <Thinking text={message.text} onLink={onLink} />;
  else if (message.timer && !owner) bubble = <TimerCard message={message} timer={message.timer} highlighted={highlighted} />;
  else if (message.alert && !owner) bubble = <AlertBubble message={message} sound={message.alert} onLink={onLink} highlighted={highlighted} />;
  // A question that takes no more answers is a quiet line, never its text; the answer the agent took, a card.
  else if (!owner && isResolvedMenu(message)) bubble = <ResolvedQuestion message={message} highlighted={highlighted} />;
  else if (!owner && message.answered) bubble = <AnsweredCard answered={message.answered} run={preview ? undefined : message.questionRun} highlighted={highlighted} />;
  else if (approval) bubble = <ApprovalCard card={approval} message={message} place={place} buttons={buttons} />;
  else if (!owner && message.secret) bubble = <SecretCard card={message.secret} message={message} />;
  else if (!owner && message.format === "progress_card" && message.progress && message.topic) bubble = <ProgressCard progress={message.progress} topic={message.topic} highlighted={highlighted} />;
  else if (!owner && message.format === "progress_update" && message.progressUpdate) bubble = <ProgressUpdateLine update={message.progressUpdate} highlighted={highlighted} />;
  else if (!card) {
    const content = <MessageContent message={message} active={latest && running} collapsed={collapsed} onToggle={toggle} gallery={gallery} onLink={onLink} />;
    bubble = imagesOnly ? (
      <div className="bubble bubble--bare">{content}</div>
    ) : (
      <div className={cx("bubble", owner ? "bubble--owner" : "bubble--agent", message.format === "progress" && "bubble--progress", isFinal(message) && "bubble--final", lastInRun && "has-tail", !firstInRun && "is-cont", highlighted && "is-found")}>{content}</div>
    );
  }

  return (
    <div
      ref={rowRef}
      className={cx("message", note ? "message--note" : origin ? "message--origin" : owner ? "message--owner" : "message--agent", message.thought && "message--thinking", firstInRun && "is-first", highlighted && "is-found", referenced && "is-referenced")}
      data-message={message.id}
      onPointerDown={(event) => {
        // A press held on a touch screen opens the menu, as a long press does on iOS: Safari sends no contextmenu for one.
        if (!preview && event.pointerType === "touch" && !(event.target as HTMLElement).closest("a[href]")) menu.fromHold(event);
      }}
      onContextMenu={(event) => {
        // A held or right-clicked link gets the browser's own menu for that link.
        if (!preview && !(event.target as HTMLElement).closest("a[href]")) menu.fromContext(event);
      }}
      onDoubleClick={(event) => {
        if (!preview && onReply && !(event.target as HTMLElement).closest("button, a, input, iframe, pre, .md-table")) onReply(message);
      }}
    >
      <div className="message__stack">
        {target && <ReplyQuote message={target} onClick={onJump ? () => onJump(target.id) : undefined} />}
        {!target && message.progressItem && <ProgressItemQuote item={message.progressItem} />}
        {owner && message.page && (
          <span className="from-page">
            <AppWindow size={12} aria-hidden /> from {message.page}
          </span>
        )}
        {bubble}
        {message.buttons.length > 0 && !approval && !message.secret && (card ? <QuestionCard card={card} message={message} buttons={buttons} onReply={onReply} /> : !readOnly && <ChoiceButtons message={message} />)}
        {message.replyPrompt && onReply && (
          <button type="button" className="btn btn--secondary btn--sm reply-prompt" onClick={() => onReply(message)}>
            <CornerUpLeft size={14} aria-hidden /> Reply
          </button>
        )}
        {/* A prompt that did not get through says so even within a run. */}
        {!note && (lastInRun || (owner && (message.receipt === "dropped" || message.receipt === "cancelled" || message.delivery === "failed" || message.delivery === "rejected"))) && (
          <div className="message__meta">
            {message.history && <History size={12} aria-label="From the transcript" />}
            {message.edited !== undefined && !["progress", "progress_card", "progress_update"].includes(message.format) && !message.timer && <span>edited</span>}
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
      {!preview && (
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
    </div>
  );
});
