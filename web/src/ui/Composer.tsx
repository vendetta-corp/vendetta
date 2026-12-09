// The message box: text with drafts, attachments, queue mode, and voice notes.
import { ArrowUp, AudioLines, Camera, ChevronLeft, ChevronUp, CircleUser, FileText, Film, ListChecks, ImagePlus, ListPlus, Lock, LockOpen, Maximize2, Mic, Minimize2, Paperclip, Plus, Square, Trash2, User, UsersRound, X } from "lucide-react";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { pasteReaches, readPaste } from "../kit/clipboard";
import { type SlashCommand, matchCommands, slashQuery } from "../kit/commands";
import { displayName, key as chatKey } from "../kit/chatState";
import { type Mention, insertMention, mentionMatches, mentionRefs, noteWarning, peopleNamed, personMention, photoMention, photoNumbers, photoRefs, photoRemoved, typingMention } from "../kit/mentions";
import type { Message } from "../kit/models";
import type { NotePerson } from "../kit/wire";
import { clock } from "../kit/time";
import { Recorder, type VoiceNote } from "../model/recorder";
import { type Outgoing, type ProgressReply, type ReplyTarget, store, useApp, voiceModeOn } from "../model/store";
import { MAX_MESSAGE_UPLOADS, MAX_UPLOAD, uploads, videoMime } from "../model/upload";
import { COMMAND_LIST, CommandPicker, commandOption } from "./Commands";
import { Button, Dialog, Menu, Spinner, cx, mod, useMenu } from "./common";
import { finePointer } from "./viewport";
import { ReplyQuote } from "./MessageRow";
import { ProgressItemQuote } from "./Progress";
import { PhotoEditor } from "./PhotoEditor";
import { FormatBar, RichField, type RichFieldHandle } from "./RichField";
import { HintChip, focusComposerSoon, useHint, useHintsShown, useShortcut } from "./shortcuts";

const MAX_PHOTO = 8 * 1024 * 1024;
const MAX_ATTACHMENTS = 10;

/** Photos go as JPEG at most 2560 px on the long side, like the iOS app sends them. */
async function preparePhoto(file: File): Promise<Outgoing> {
  const bitmap = await createImageBitmap(file);
  const scale = Math.min(1, 2560 / Math.max(bitmap.width, bitmap.height));
  if (scale === 1 && ["image/jpeg", "image/png", "image/webp"].includes(file.type) && file.size <= MAX_PHOTO) {
    bitmap.close();
    return { kind: "photo", mime: file.type, data: file, fileName: file.name };
  }
  const canvas = document.createElement("canvas");
  canvas.width = Math.round(bitmap.width * scale);
  canvas.height = Math.round(bitmap.height * scale);
  canvas.getContext("2d")!.drawImage(bitmap, 0, 0, canvas.width, canvas.height);
  bitmap.close();
  for (const quality of [0.85, 0.7, 0.55]) {
    const blob = await new Promise<Blob | null>((resolve) => canvas.toBlob(resolve, "image/jpeg", quality));
    if (blob && blob.size <= MAX_PHOTO) return { kind: "photo", mime: "image/jpeg", data: blob, fileName: file.name.replace(/\.\w+$/, "") + ".jpg" };
  }
  throw new Error("This photo is too large to send.");
}

/**
 * Files as they attach: photos made fit to send, MP4 and MOV videos to upload
 * as video, anything else as a file, uploaded first when large. What can't go says why.
 */
export async function prepareFiles(files: File[], have: number): Promise<Outgoing[]> {
  const out: Outgoing[] = [];
  for (const file of files.slice(0, Math.max(0, MAX_ATTACHMENTS - have))) {
    try {
      const video = videoMime(file);
      if (file.type.startsWith("image/") && file.type !== "image/svg+xml" && file.type !== "image/gif") out.push(await preparePhoto(file));
      else if (file.size > MAX_UPLOAD) store.showToast(`${file.name} is over 256 MB.`, true);
      else if (video) out.push({ kind: "video", mime: video, data: file, fileName: file.name });
      else {
        // Only MP4 and MOV play as video; another kind goes as a file.
        if (file.type.startsWith("video/")) store.showToast(`${file.name} goes as a file: only MP4 and MOV videos play in the chat.`);
        out.push({ kind: "document", mime: file.type || "application/octet-stream", data: file, fileName: file.name });
      }
    } catch (error) {
      store.showToast(error instanceof Error ? error.message : "That file could not be attached.", true);
    }
  }
  if (files.length > MAX_ATTACHMENTS - have) store.showToast("Up to ten attachments at once.", true);
  return out;
}

/** Attachments added to those already there: ten at most, their videos and files over 20 MB 1 GB together. */
export function attachAll(current: Outgoing[], added: Outgoing[]): Outgoing[] {
  let bytes = current.filter(uploads).reduce((sum, a) => sum + a.data.size, 0);
  const kept = added.filter((a) => {
    if (!uploads(a)) return true;
    if (bytes + a.data.size > MAX_MESSAGE_UPLOADS) return false;
    bytes += a.data.size;
    return true;
  });
  if (kept.length < added.length) store.showToast("A message's videos and files over 20 MB take 1 GB together at most.", true);
  return [...current, ...kept].slice(0, MAX_ATTACHMENTS);
}

/** Object URLs for the attachments' photos, by place; "" for the rest. */
function usePhotoUrls(attachments: Outgoing[]): string[] {
  const [urls, setUrls] = useState<string[]>([]);
  useEffect(() => {
    const made = attachments.map((a) => (a.kind === "photo" ? URL.createObjectURL(a.data) : ""));
    setUrls(made);
    return () => made.forEach((u) => u && URL.revokeObjectURL(u));
  }, [attachments]);
  return urls;
}

/** The attachments about to go; with `onEdit`, a photo opens to be drawn on, cropped, or turned. */
export function AttachmentTray({ attachments, onRemove, onEdit }: { attachments: Outgoing[]; onRemove: (index: number) => void; onEdit?: (index: number) => void }) {
  const urls = usePhotoUrls(attachments);
  return (
    <div className="tray" aria-label="Attachments">
      {attachments.map((a, i) => (
        <div className="tray__item" key={i}>
          {a.kind === "photo" && urls[i] && onEdit ? (
            <button type="button" className="tray__edit" onClick={() => onEdit(i)} aria-label={`Edit ${a.fileName ?? "photo"}`} title="Draw on, crop, or turn">
              <img src={urls[i]} alt="" />
            </button>
          ) : a.kind === "photo" && urls[i] ? (
            <img src={urls[i]} alt="" />
          ) : (
            <span className="tray__file">
              {a.kind === "video" ? <Film size={20} aria-hidden /> : <FileText size={20} aria-hidden />}
              <span>{a.fileName ?? "File"}</span>
            </span>
          )}
          <button type="button" className="tray__remove" onClick={() => onRemove(i)} aria-label={`Remove ${a.fileName ?? "attachment"}`}>
            <X size={12} />
          </button>
        </div>
      ))}
    </div>
  );
}

/** Talk instead of typing: voice mode, beside the field. */
export function ComposerModes({ topic, compact }: { topic?: string; compact?: boolean }) {
  const voiceOn = useApp(voiceModeOn);
  if (!voiceOn) return null;
  return (
    <div className={cx("modes", compact && "modes--compact")}>
      <Button size="sm" variant="ghost" icon={<AudioLines size={15} />} onClick={() => store.startVoiceMode(topic)} title="Talk with the agent and hear its replies" label={compact ? "Voice mode" : undefined}>
        {compact ? undefined : "Voice"}
      </Button>
    </div>
  );
}

/** Hold to record and release to send; slide left to cancel, or up to lock and keep recording hands-free. */
export function VoiceButton({ recorder, onNote, cancelling, setCancelling }: { recorder: Recorder; onNote: (note: VoiceNote) => void; cancelling: boolean; setCancelling: (v: boolean) => void }) {
  const press = useRef<{ began: number; x: number; y: number; sendsLocked: boolean; settled: boolean } | null>(null);
  const [lift, setLift] = useState(0);
  const [holding, setHolding] = useState(false);
  const level = useApp(() => recorder.level);
  const locked = useApp(() => recorder.locked);

  const begin = async (lock: boolean) => {
    if (!(await recorder.start())) {
      if (press.current) press.current.settled = true;
      setHolding(false);
      // A slide up while the microphone was starting locked a recording that never began.
      recorder.locked = false;
      store.changed();
      store.showToast("Microphone access is needed for voice notes.", true);
      return;
    }
    if (lock && recorder.active) {
      recorder.locked = true;
      store.changed();
    }
  };
  const sendLocked = () => {
    void recorder.finish().then((note) => (note ? onNote(note) : store.showToast("Too short to send.", true)));
  };
  return (
    <div className={cx("voice-button", holding && "is-holding", cancelling && "is-cancelling", locked && "is-locked")}>
      {holding && (
        <span className="lock-hint" style={{ transform: `translate(-50%, ${-lift * 34}px)` }} aria-hidden>
          {lift > 0.85 ? <Lock size={14} /> : <LockOpen size={14} />}
          <ChevronUp size={12} className="lock-hint__chevron" style={{ opacity: 1 - lift }} />
        </span>
      )}
      {holding && <span className="voice-button__halo" style={{ transform: `scale(${1 + level * 0.6})` }} aria-hidden />}
      <button
        type="button"
        className="voice-button__core"
        aria-label={locked ? "Send voice message" : "Record a voice message"}
        title={locked ? "Send voice message" : "Hold to record, slide up to lock"}
        onPointerDown={(event) => {
          if (event.button !== 0) return;
          event.currentTarget.setPointerCapture(event.pointerId);
          press.current = { began: performance.now(), x: event.clientX, y: event.clientY, sendsLocked: recorder.locked, settled: false };
          if (!recorder.locked) {
            setHolding(true);
            begin(false);
          }
        }}
        onPointerMove={(event) => {
          const current = press.current;
          // The gesture counts from the press, not from when the microphone is live: a microphone can take
          // a moment to start, and a slide made meanwhile would otherwise be lost.
          if (!current || current.sendsLocked || current.settled) return;
          const dx = event.clientX - current.x;
          const dy = event.clientY - current.y;
          setLift(Math.min(1, Math.max(0, -dy / 70)));
          const cancel = dx < -45;
          if (cancel !== cancelling) setCancelling(cancel);
          if (dx < -90) {
            current.settled = true;
            setCancelling(false);
            setHolding(false);
            setLift(0);
            recorder.finish(true);
          } else if (dy < -70) {
            current.settled = true;
            recorder.locked = true;
            setHolding(false);
            setLift(0);
            store.changed();
          }
        }}
        onPointerUp={() => {
          const current = press.current;
          press.current = null;
          setLift(0);
          setHolding(false);
          setCancelling(false);
          if (!current) return;
          if (current.sendsLocked) sendLocked();
          else if (current.settled) return;
          else if (performance.now() - current.began < 300) {
            // Too short to be a hold: drop it and say how recording works.
            recorder.finish(true);
            store.showToast("Hold to record. Slide up to lock.");
          } else {
            void recorder.finish().then((note) => note && onNote(note));
          }
        }}
        onPointerCancel={() => {
          press.current = null;
          setHolding(false);
          setLift(0);
          if (!recorder.locked) recorder.finish(true);
        }}
        onKeyDown={(event) => {
          // From the keyboard, Enter or Space records hands-free and sends when pressed again.
          if (event.key !== "Enter" && event.key !== " ") return;
          event.preventDefault();
          if (recorder.locked) sendLocked();
          else if (!recorder.active) begin(true);
        }}
      >
        {locked ? <ArrowUp size={18} /> : <Mic size={18} />}
      </button>
    </div>
  );
}

/** A shared chat's other people, then the message's own photos, then agents and tasks, matching the @ word being typed. */
function MentionPicker({ term, attachments, people, active, setActive, pick }: { term: string; attachments: Outgoing[]; people: NotePerson[]; active: number; setActive: (i: number) => void; pick: (m: Mention) => void }) {
  useApp((s) => s.state);
  useApp((s) => s.history);
  useApp((s) => s.tasks);
  const personalHub = useApp((s) => s.state.personalHub);
  useEffect(() => {
    // Chats' conversation keys come from history; tasks from the hub.
    if (!store.history) store.refreshHistory();
    if (!store.tasks && !store.tasksLoading && personalHub) store.refreshTasks();
  }, [personalHub]);
  const matches = mentionMatchesFor(term, attachments, people);
  const urls = usePhotoUrls(attachments);
  const list = useRef<HTMLUListElement>(null);
  useEffect(() => {
    list.current?.querySelector(".is-active")?.scrollIntoView({ block: "nearest" });
  }, [active]);
  // Tasks and providers are still on their way: nothing reads as missing yet.
  const loading = useApp((s) => s.historyLoading || s.tasksLoading);
  if (!matches.length && loading) {
    return (
      <p className="mentions mentions--empty muted small">
        <Spinner size={13} label="Loading mentions" /> Loading
      </p>
    );
  }
  if (!matches.length) return <p className="mentions mentions--empty muted small">{term ? `Nothing matches “${term}”` : "No agents or tasks to mention"}</p>;
  return (
    <ul className="mentions" role="listbox" aria-label="Mention" id="mention-list" ref={list}>
      {matches.map((m, i) => (
        <li
          key={`${m.kind}:${m.id}`}
          id={`mention-${i}`}
          role="option"
          aria-selected={i === active}
          className={cx("mention", i === active && "is-active")}
          onPointerDown={(e) => e.preventDefault()}
          onPointerEnter={() => setActive(i)}
          onClick={() => pick(m)}
        >
          {m.kind === "person" ? (
            <User size={16} className="mention__icon" aria-hidden />
          ) : m.kind === "photo" ? (
            urls[Number(m.id) - 1] ? <img src={urls[Number(m.id) - 1]} alt="" className="mention__thumb" /> : <span className="mention__thumb" aria-hidden />
          ) : m.kind === "agent" ? (
            <CircleUser size={16} className="mention__icon" aria-hidden />
          ) : (
            <ListChecks size={16} className="mention__icon" aria-hidden />
          )}
          <span className="mention__name">{m.name}</span>
          {m.kind === "person" && <span className="mention__detail">Person</span>}
          {m.details.map((d) => (
            <span key={d} className="mention__detail">
              {d}
            </span>
          ))}
        </li>
      ))}
    </ul>
  );
}

/** The picked mentions with what the app knows now, such as a conversation key that loaded after the pick. */
function current(mentioned: Mention[]): Mention[] {
  const fresh = store.mentions();
  return mentioned.map((m) => fresh.find((f) => f.kind === m.kind && f.id === m.id && f.name === m.name) ?? m);
}

/** A shared chat's people first, then the message's photos, by their place among its attachments, then agents and tasks. */
function mentionMatchesFor(term: string, attachments: Outgoing[], people: NotePerson[]): Mention[] {
  const first = [...people.map(personMention), ...photoNumbers(attachments).map(photoMention)];
  return [...first, ...store.mentions()].filter((m) => mentionMatches(m, term)).slice(0, 30 + first.length);
}

/** How long a recording may go on, once a minute or less is left: it is sent when this runs out. */
function TimeLeft({ recorder }: { recorder: Recorder }) {
  const left = useApp(() => recorder.timeLeft);
  if (left === undefined) return null;
  return (
    <span className="recording__left num" role="timer" aria-label={`${left} ${left === 1 ? "second" : "seconds"} left`} title="Sent when the time runs out">
      {clock(left)} left
    </span>
  );
}

export function RecordingBar({ recorder, cancelling }: { recorder: Recorder; cancelling: boolean }) {
  const elapsed = useApp(() => recorder.elapsed);
  const levels = useApp(() => recorder.levels);
  const locked = useApp(() => recorder.locked);
  return (
    <div className={cx("recording", cancelling && "is-cancelling")} role="status" aria-label="Recording">
      {locked && (
        <button type="button" className="icon-button icon-button--danger" onClick={() => recorder.finish(true)} aria-label="Delete recording" title="Delete recording">
          <Trash2 size={16} />
        </button>
      )}
      <span className="recording__dot" aria-hidden />
      <span className="recording__time num">{clock(elapsed)}</span>
      <TimeLeft recorder={recorder} />
      <span className="recording__wave" aria-hidden>
        {levels.map((l, i) => (
          <span key={i} style={{ height: `${Math.max(10, l * 100)}%`, opacity: 0.35 + (0.65 * i) / levels.length }} />
        ))}
      </span>
      {!locked && (
        <span className="recording__cancel">
          <ChevronLeft size={14} aria-hidden /> Slide to cancel
        </span>
      )}
    </div>
  );
}

/**
 * Records a voice note for a chat from the list, without opening it: recording
 * starts at once, Send sends it, and Delete or closing drops it.
 */
export function QuickVoiceNote({ topic, title, onClose }: { topic: string; title: string; onClose: () => void }) {
  const recorderRef = useRef<Recorder>(null);
  if (!recorderRef.current) {
    recorderRef.current = new Recorder();
    recorderRef.current.onChange = () => store.changed();
  }
  const recorder = recorderRef.current;
  const recording = useApp(() => recorder.active);
  const elapsed = useApp(() => recorder.elapsed);
  const levels = useApp(() => recorder.levels);
  const limit = useApp(() => recorder.limitReached);
  const send = useCallback(() => {
    const finished = recorder.finish();
    onClose();
    void finished.then((note) => {
      if (!note) return store.showToast("Too short to send.", true);
      // A note that fails waits in the chat, ready to send again.
      if (store.isOnline) store.showToast(`Voice note sent to ${title}`);
      else store.showToast(`Offline: the voice note waits unsent in ${title}.`, true);
      store.sendVoice(topic, note);
    });
  }, [recorder, onClose, title, topic]);
  // Where a note closed unsent waits, as the chat is named when it closes.
  const where = useRef({ topic, title });
  where.current = { topic, title };
  useEffect(() => {
    let open = true;
    recorder.start().then((ok) => {
      if (ok || !open) return;
      store.showToast("Microphone access is needed for voice notes.", true);
      onClose();
    });
    return () => {
      open = false;
      // Closed without Send or Delete, as by Escape: what was said waits unsent in the chat.
      const { topic: at, title: named } = where.current;
      void recorder.finish().then((note) => {
        if (!note) return;
        store.keepVoice(at, note, "Not sent: the voice note was closed");
        store.showToast(`The voice note waits unsent in ${named}`);
      });
    };
  }, [recorder, onClose]);
  useEffect(() => {
    if (limit) send();
  }, [limit, send]);
  return (
    <Dialog
      title="Voice note"
      onClose={onClose}
      className="quick-voice"
      footer={
        <>
          <Button
            variant="secondary"
            label="Delete"
            icon={<Trash2 size={15} />}
            onClick={() => {
              recorder.finish(true);
              onClose();
            }}
          />
          <Button variant="primary" label="Send" icon={<ArrowUp size={15} />} onClick={send} disabled={!recording} />
        </>
      }
    >
      <p className="muted small quick-voice__to">{title}</p>
      <div className="recording" role="status" aria-label="Recording">
        <span className="recording__dot" aria-hidden />
        <span className="recording__time num">{clock(elapsed)}</span>
        <TimeLeft recorder={recorder} />
        <span className="recording__wave" aria-hidden>
          {levels.map((l, i) => (
            <span key={i} style={{ height: `${Math.max(10, l * 100)}%`, opacity: 0.35 + (0.65 * i) / levels.length }} />
          ))}
        </span>
      </div>
    </Dialog>
  );
}

export function Composer({
  topic,
  replyTo,
  setReplyTo,
  progressReply,
  running,
  queuing = false,
  pending,
  clearPending,
}: {
  topic?: string;
  replyTo?: Message;
  setReplyTo: (m?: Message) => void;
  /** The Progress item it replies to, in place of a message. */
  progressReply?: ProgressReply;
  /** The agent's turn runs: Send still sends now; Queue keeps a message for after the turn, and Stop ends it. */
  running: boolean;
  /** The agent is starting: what is written joins the chat's queue, which goes after its first turn. */
  queuing?: boolean;
  pending: Outgoing[];
  clearPending: () => void;
}) {
  const [text, setText] = useState(() => store.draft(topic));
  const [attachments, setAttachments] = useState<Outgoing[]>([]);
  /** The attached photo open in the editor, by place. */
  const [editing, setEditing] = useState<number>();
  const [cancelling, setCancelling] = useState(false);
  const recorderRef = useRef<Recorder>(null);
  if (!recorderRef.current) {
    recorderRef.current = new Recorder();
    recorderRef.current.onChange = () => store.changed();
  }
  const recorder = recorderRef.current;
  const recording = useApp(() => recorder.active);
  const limit = useApp(() => recorder.limitReached);
  const voiceOn = useApp((s) => s.state.transcription);
  const talkOn = useApp(voiceModeOn);
  const field = useRef<RichFieldHandle>(null);
  const files = useRef<HTMLInputElement>(null);
  const photos = useRef<HTMLInputElement>(null);
  const camera = useRef<HTMLInputElement>(null);
  const attachMenu = useMenu();
  // Agents and tasks picked with @, referenced when the message goes.
  const [mentioned, setMentioned] = useState<Mention[]>([]);
  /** The caret's line before it, for @ mentions; null without a caret. */
  const [before, setBefore] = useState<string | null>(null);
  /** Text is selected in the field: the format bar shows. */
  const [selected, setSelected] = useState(false);
  const onCaret = useCallback((head: string | null, sel: boolean) => {
    setBefore(head);
    setSelected(sel);
  }, []);
  const [activeMention, setActiveMention] = useState(0);
  const [dismissed, setDismissed] = useState<string | null>(null);
  const term = before !== null && !recording && dismissed !== text ? typingMention(before) : undefined;
  useEffect(() => setActiveMention(0), [term]);
  const pickMention = (mention: Mention) => {
    if (before === null) return;
    // What changes is the @ word typed: it becomes the name, as typing it would.
    const head = insertMention(mention, before);
    let same = 0;
    while (same < before.length && same < head.length && before[same] === head[same]) same++;
    field.current?.replaceBefore(before.length - same, head.slice(same));
    // A photo shows as a chip; its reference comes from the text when it goes.
    // A person makes the message a note, from the text alone.
    if (mention.kind === "photo") field.current?.redraw();
    else if (mention.kind !== "person") setMentioned((m) => [...m, mention]);
  };

  // The agent's slash commands while a command name is typed; not in replies, which refuse them.
  const typingCommand = !!topic && !replyTo && !progressReply && !recording && slashQuery(text) !== undefined;
  const chatCommands = useApp((s) => (topic ? s.commands.get(topic) : undefined));
  const commandsAsked = !!chatCommands;
  useEffect(() => {
    // Asked the first time a command is typed, and again once a new connection dropped the list.
    if (typingCommand && topic) void store.loadCommands(topic);
  }, [typingCommand, topic, commandsAsked]);
  const commandQuery = typingCommand && dismissed !== text ? slashQuery(text) : undefined;
  const commandList = chatCommands?.list;
  const commandMatches = useMemo(() => (commandQuery !== undefined && commandList ? matchCommands(commandList.commands, commandQuery) : []), [commandQuery, commandList]);
  const showsCommands = commandQuery !== undefined && (commandMatches.length > 0 || !chatCommands || chatCommands.loading);
  // No row is highlighted until an arrow key picks one, so Enter still sends what is typed.
  const [activeCommand, setActiveCommand] = useState(-1);
  useEffect(() => setActiveCommand(-1), [commandQuery, commandList]);
  const highlighted = activeCommand < commandMatches.length ? activeCommand : -1;
  const pickCommand = (command: SlashCommand) => {
    setText(`/${command.name} `);
    field.current?.focus();
  };

  // The reply a recording answers, for a note kept when the chat closes.
  const replying = useRef(replyTo);
  replying.current = replyTo;
  // The chat whose draft attachments have been restored: until then, nothing is saved over them.
  const [restored, setRestored] = useState<string | null>(null);
  // A draft put in from outside, such as a page's Save as app, shows at once.
  const put = useApp((s) => (s.draftPut?.key === chatKey(topic) ? s.draftPut.n : 0));
  useEffect(() => {
    if (put) setText(store.draft(topic));
  }, [put]);
  useEffect(() => {
    setText(store.draft(topic));
    setAttachments([]);
    setMentioned([]);
    setEditing(undefined);
    setRestored(null);
    let live = true;
    void store.draftAttachments(topic).then((kept) => {
      if (!live) return;
      // Anything attached meanwhile comes after them, so the text's photo numbers still hold.
      if (kept.length) setAttachments((now) => [...kept, ...now].slice(0, MAX_ATTACHMENTS));
      setRestored(chatKey(topic));
    });
    return () => {
      live = false;
      // Leaving the chat while recording keeps what was said, unsent, in the chat.
      const reply = replying.current?.id;
      void recorder.finish().then((note) => {
        if (!note) return;
        store.keepVoice(topic, note, "Not sent: the chat closed while recording", reply);
        store.showToast(`The voice note waits unsent in ${topic ? displayName(store.state, topic) : "Vendetta"}`);
      });
    };
  }, [topic, recorder]);
  useEffect(() => store.setDraft(text, topic), [text, topic]);
  useEffect(() => {
    if (restored === chatKey(topic)) store.setDraftAttachments(attachments, topic);
  }, [attachments, topic, restored]);
  useEffect(() => {
    if (pending.length) {
      setAttachments((current) => attachAll(current, pending));
      clearPending();
      field.current?.focus();
    }
  }, [pending, clearPending]);
  useEffect(() => {
    if (replyTo || progressReply) field.current?.focus();
  }, [replyTo, progressReply]);
  /** What a send replies to: the message, else the Progress item. */
  const reply: ReplyTarget | undefined = replyTo?.id ?? progressReply;
  const clearReply = useCallback(() => {
    setReplyTo(undefined);
    store.replyToProgressItem(undefined);
  }, [setReplyTo]);
  // Opening a chat, or another one, puts the caret here on a computer with a keyboard,
  // unless the owner is typing elsewhere; a touch screen keeps its keyboard down.
  useEffect(() => {
    focusComposerSoon();
  }, [topic]);
  useShortcut("focusComposer", () => {
    if (!field.current) return false;
    field.current.focus();
  });
  // Pasted photos and files attach as picked ones do, pasted in the field or anywhere in
  // the chat outside other inputs and dialogs; text pasted with them still goes in the field.
  const attachedCount = useRef(0);
  attachedCount.current = attachments.length;
  useEffect(() => {
    const onPaste = (event: ClipboardEvent) => {
      const el = field.current?.element;
      if (!el || !event.clipboardData || !pasteReaches(event.target, el)) return;
      // The field puts pasted text in itself; elsewhere, a paste another handler took is theirs.
      const inField = event.target instanceof Node && el.contains(event.target);
      if (event.defaultPrevented && !inField) return;
      const pasted = readPaste(event.clipboardData);
      if (!pasted.files.length) return;
      if (!pasted.text || !inField) event.preventDefault();
      if (!inField) el.focus();
      void prepareFiles(pasted.files, attachedCount.current).then((prepared) => setAttachments((a) => attachAll(a, prepared)));
    };
    document.addEventListener("paste", onPaste);
    return () => document.removeEventListener("paste", onPaste);
  }, []);
  // Telegram's expand shows once the text takes more than one line.
  const [multiLine, setMultiLine] = useState(false);
  const focusHint = useHint("focusComposer");
  const hintsOn = useHintsShown();
  const [expanded, setExpanded] = useState(false);
  useLayoutEffect(() => {
    const el = field.current?.element;
    if (!el) return setMultiLine(false);
    const style = getComputedStyle(el);
    const line = parseFloat(style.lineHeight) || 20;
    const padding = parseFloat(style.paddingTop) + parseFloat(style.paddingBottom);
    setMultiLine(el.scrollHeight - padding > line * 1.5);
  }, [text, recording]);
  useEffect(() => {
    if (!text) setExpanded(false);
  }, [text]);

  const sendNote = useCallback(
    (note: VoiceNote) => {
      store.sendVoice(topic, note, reply);
      clearReply();
    },
    [topic, reply, clearReply],
  );
  useEffect(() => {
    if (!limit) return;
    void recorder.finish().then((note) => note && sendNote(note));
  }, [limit, recorder, sendNote]);

  // A shared chat's other people, asked once the draft has an @ in it, once each time the chat opens.
  const sharedChat = useApp((s) => {
    const info = topic ? s.state.topics[topic] : undefined;
    return !!info && (!!info.shared || !!info.shares?.length);
  });
  const [people, setPeople] = useState<NotePerson[]>([]);
  const peopleAsked = useRef<string>(undefined);
  const openTopic = useRef(topic);
  openTopic.current = topic;
  useEffect(() => {
    peopleAsked.current = undefined;
    setPeople([]);
  }, [topic]);
  const wantsPeople = sharedChat && !!topic && text.includes("@");
  // A reply lost with its connection is asked for again once the link is back.
  const online = useApp((s) => s.link.kind === "online");
  useEffect(() => {
    if (!wantsPeople || !online || !topic || peopleAsked.current === topic) return;
    peopleAsked.current = topic;
    void store.notePeople(topic).then((list) => {
      if (peopleAsked.current !== topic) return;
      if (list) setPeople(list);
      else peopleAsked.current = undefined;
    });
  }, [wantsPeople, online, topic]);
  // Naming any of them makes the message a note for the people of the chat, never the agent.
  const named = sharedChat ? peopleNamed(text, people) : [];
  const noting = named.length > 0;
  /** What keeps the message from going as a note: it takes no attachments and is no reply. */
  const noteHeld = !noting ? undefined : attachments.length && reply ? "Remove the attachments and the reply to send it as a note." : attachments.length ? "Remove the attachments to send it as a note." : reply ? "Cancel the reply to send it as a note." : undefined;
  const [writingNote, setWritingNote] = useState(false);
  const writeNote = async () => {
    const typed = text.trim();
    if (!topic || !typed || noteHeld || writingNote) return;
    setWritingNote(true);
    const sent = await store.addNote(topic, typed, named.map((p) => p.name));
    setWritingNote(false);
    if (!sent) return;
    // The note arrives as a message; its draft goes, in whichever chat is open now.
    if (openTopic.current === topic) {
      setText("");
      setExpanded(false);
    } else store.setDraft("", topic);
  };

  const canSend = !!text.trim() || attachments.length > 0;
  // One message for after this turn, never a mode: only while the turn runs, and only text.
  // Simple mode has no queue: Send sends, which agents take mid-turn too.
  const simple = useApp((s) => s.simple);
  const queues = ((running && !simple) || queuing) && !!topic && !attachments.length && !!text.trim() && !noting;
  const interrupting = useApp((s) => !!topic && s.interrupting.has(topic));
  const stops = running && !!topic && !recording && !canSend;

  const send = () => {
    if (noting) return void writeNote();
    if (!canSend) return;
    // Starting: text waits in the queue; photos, files, and voice notes wait for the agent.
    if (queuing) return void (queues && enqueue());
    store.send(text, topic, reply, attachments, [...mentionRefs(text, current(mentioned)), ...photoRefs(text, attachments)]);
    setText("");
    setExpanded(false);
    setMentioned([]);
    setAttachments([]);
    clearReply();
  };
  const enqueue = async () => {
    if (!topic) return;
    const typed = text.trim();
    if (!typed) return;
    const mentions = mentionRefs(typed, current(mentioned));
    setText("");
    setMentioned([]);
    if (!(await store.queue("add", topic, { text: typed, mentions }))) setText(typed);
  };

  const placeholder = replyTo?.replyPrompt || replyTo?.question ? "Your answer" : queuing ? "Queue a message" : topic ? "Message" : "Message Vendetta";

  return (
    <div className={cx("composer", expanded && "composer--expanded")} role={expanded ? "dialog" : undefined} aria-label={expanded ? "Full-screen editor" : undefined}>
      {expanded && (
        <div className="composer__top">
          <FormatBar field={field} />
        </div>
      )}
      {!expanded && selected && <FormatBar field={field} className="composer__format" />}
      {(replyTo || progressReply) && (
        <div className="composer__reply">
          {replyTo ? <ReplyQuote message={replyTo} /> : progressReply && <ProgressItemQuote item={progressReply} />}
          <Button variant="ghost" size="sm" label="Cancel reply" icon={<X size={15} />} onClick={clearReply} />
        </div>
      )}
      {term !== undefined && <MentionPicker term={term} attachments={attachments} people={people} active={activeMention} setActive={setActiveMention} pick={pickMention} />}
      {showsCommands && <CommandPicker matches={commandMatches} loading={!chatCommands || chatCommands.loading} active={highlighted} pick={pickCommand} />}
      {attachments.length > 0 && (
        <AttachmentTray
          attachments={attachments}
          onRemove={(i) => {
            setAttachments((a) => a.filter((_, j) => j !== i));
            // What the text names as `@Photo N` follows: the removed one goes, later ones move down.
            setText((t) => photoRemoved(t, i + 1));
            setEditing(undefined);
          }}
          onEdit={setEditing}
        />
      )}
      {editing !== undefined && attachments[editing]?.kind === "photo" && (
        <PhotoEditor
          photo={attachments[editing]}
          onCancel={() => {
            setEditing(undefined);
            field.current?.focus();
          }}
          onDone={(edited) => {
            // In place, so the text's `@Photo N` names still hold.
            const at = editing;
            setAttachments((a) => a.map((x, j) => (j === at ? edited : x)));
            setEditing(undefined);
            field.current?.focus();
          }}
        />
      )}
      {/* Voice mode, a chip above the field, leaving the field its width; while a turn runs it is on the working line. */}
      {!running && !queuing && !simple && !recording && talkOn && (
        <div className="modes composer__modes">
          <button type="button" className="q-chip composer__voice" onClick={() => store.startVoiceMode(topic)} title="Talk with the agent and hear its replies">
            <AudioLines size={13} aria-hidden />
            Voice
          </button>
        </div>
      )}
      {noting && !recording && (
        <p className="composer__note" role="status">
          <UsersRound size={14} aria-hidden />
          <span>
            {noteWarning()}
            {noteHeld && <> {noteHeld}</>}
          </span>
        </p>
      )}
      <div className="composer__row">
        {recording ? (
          <RecordingBar recorder={recorder} cancelling={cancelling} />
        ) : (
          <>
            {/* Starting: photos, files, and voice wait until it is ready, as on iOS. */}
            {!queuing && <Button variant="ghost" label="Attach" icon={<Plus size={20} />} onClick={attachMenu.fromButton} className="composer__attach" />}
            <RichField
              ref={field}
              className="composer__field"
              value={text}
              onChange={setText}
              placeholder={placeholder}
              label={placeholder}
              aria-autocomplete={showsCommands ? "list" : undefined}
              aria-controls={showsCommands ? (commandMatches.length ? COMMAND_LIST : undefined) : term !== undefined ? "mention-list" : undefined}
              aria-activedescendant={showsCommands ? (highlighted >= 0 ? commandOption(highlighted) : undefined) : term !== undefined ? `mention-${activeMention}` : undefined}
              onCaret={onCaret}
              onFocus={() => {
                // Conversation keys for @ mentions come from history; have them before a pick.
                if (!store.history && !store.historyLoading) store.refreshHistory();
              }}
              onKeyDown={(event) => {
                if (showsCommands) {
                  const count = commandMatches.length;
                  const plain = !event.shiftKey && !event.ctrlKey && !event.metaKey && !event.altKey;
                  if (event.key === "Escape") {
                    event.preventDefault();
                    setDismissed(text);
                    return;
                  }
                  if (count && (event.key === "ArrowDown" || event.key === "ArrowUp")) {
                    event.preventDefault();
                    const down = event.key === "ArrowDown";
                    setActiveCommand(highlighted < 0 ? (down ? 0 : count - 1) : (highlighted + (down ? 1 : count - 1)) % count);
                    return;
                  }
                  // Tab completes the highlighted command, or the best match.
                  if (count && event.key === "Tab" && plain) {
                    event.preventDefault();
                    pickCommand(commandMatches[Math.max(0, highlighted)].command);
                    return;
                  }
                  if (highlighted >= 0 && event.key === "Enter" && plain && !event.nativeEvent.isComposing) {
                    event.preventDefault();
                    pickCommand(commandMatches[highlighted].command);
                    return;
                  }
                }
                if (term !== undefined) {
                  const count = mentionMatchesFor(term, attachments, people).length;
                  if (event.key === "Escape") {
                    event.preventDefault();
                    setDismissed(text);
                    return;
                  }
                  if (count && (event.key === "ArrowDown" || event.key === "ArrowUp")) {
                    event.preventDefault();
                    setActiveMention((activeMention + (event.key === "ArrowDown" ? 1 : count - 1)) % count);
                    return;
                  }
                  if (count && (event.key === "Tab" || (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing))) {
                    event.preventDefault();
                    pickMention(mentionMatchesFor(term, attachments, people)[Math.min(activeMention, count - 1)]);
                    return;
                  }
                }
                if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) {
                  event.preventDefault();
                  if ((event.ctrlKey || event.metaKey) && topic && !simple && !noting) enqueue();
                  else send();
                }
                if (event.key === "Escape" && expanded) {
                  event.preventDefault();
                  setExpanded(false);
                } else if (event.key === "Escape" && reply) {
                  // The reply goes first; the next Escape leaves the box.
                  event.preventDefault();
                  clearReply();
                }
              }}
            />
            {/* While it is empty: the keys that reach the box from outside, and Esc that leaves it once inside. */}
            {!text && !expanded && hintsOn && (
              <span className="composer__hints">
                {focusHint && <HintChip keys={focusHint} className="composer__hint--away" />}
                <HintChip keys="Esc" className="composer__hint--in" />
              </span>
            )}
            {/* With text typed while the turn runs: the key that queues it, beside Queue. */}
            {queues && !queuing && !expanded && !multiLine && hintsOn && (
              <span className="composer__hints composer__hints--queue">
                <HintChip keys={`${mod}+Enter`} />
              </span>
            )}
            {/* In the box's top-right corner, as Telegram's: Expand once the text is multi-line, Collapse full screen. */}
            {(multiLine || expanded) && (
              <button
                type="button"
                className="composer__expand"
                aria-label={expanded ? "Collapse" : "Expand"}
                title={expanded ? "Back to the chat" : "Write in full screen"}
                onClick={() => {
                  setExpanded(!expanded);
                  field.current?.focus();
                }}
              >
                {expanded ? <Minimize2 size={14} /> : <Maximize2 size={14} />}
              </button>
            )}
          </>
        )}
        {/* While the turn runs with nothing typed: Stop beside the mic. Once text is typed: Queue beside Send; with attachments, Send alone. Stop is in the chat's menu too. */}
        {stops && (
          <button type="button" className="stop-button" onClick={() => void store.interruptAgent(topic!)} disabled={interrupting} aria-label="Stop" title="Stop: end the agent’s turn">
            <Square size={14} fill="currentColor" />
          </button>
        )}
        {/* While the turn runs with text typed: Queue, where the voice button was, beside Send. */}
        {queues && !recording && (
          <button
            type="button"
            className={queuing ? "send-button queue-button" : "stop-button queue-button"}
            onClick={() => void enqueue()}
            aria-label={queuing ? "Queue" : "Queue for after this turn"}
            title={queuing ? "Sends it once the agent is ready (Enter)" : `Queue for after this turn (${mod}+Enter)`}
          >
            <ListPlus size={17} />
          </button>
        )}
        {stops && !voiceOn ? null : queuing && !recording ? (
          // Starting: Queue alone; photos, files, and voice notes wait until it has started.
          queues ? null : (
            <button type="button" className="send-button" disabled aria-label="Queue" title={attachments.length ? "Photos and files go once the agent is ready" : "Type a message to queue"}>
              <ListPlus size={17} />
            </button>
          )
        ) : canSend && !recording ? (
          <button
            type="button"
            className="send-button"
            onClick={send}
            disabled={noting && (!!noteHeld || writingNote)}
            aria-label={noting ? "Send note" : "Send"}
            title={noting ? (noteHeld ?? "Send to the people of this chat (Enter)") : topic && !simple && !attachments.length ? `Send (Enter). Queue for after the turn with ${mod}+Enter` : "Send (Enter)"}
          >
            <ArrowUp size={18} />
          </button>
        ) : voiceOn || recording ? (
          <VoiceButton recorder={recorder} onNote={sendNote} cancelling={cancelling} setCancelling={setCancelling} />
        ) : (
          // Without transcription there is no voice note: only text to send.
          <button type="button" className="send-button" disabled aria-label="Send" title="Type a message to send">
            <ArrowUp size={18} />
          </button>
        )}
      </div>
      <input
        ref={photos}
        type="file"
        accept="image/*,video/*"
        multiple
        hidden
        onChange={async (event) => {
          const prepared = await prepareFiles([...(event.target.files ?? [])], attachments.length);
          setAttachments((a) => attachAll(a, prepared));
          event.target.value = "";
        }}
      />
      {/* A phone's camera, as iOS offers it: `capture` asks the browser for the camera instead of the library. */}
      <input
        ref={camera}
        type="file"
        accept="image/*"
        capture="environment"
        hidden
        aria-label="Take a photo"
        onChange={async (event) => {
          const prepared = await prepareFiles([...(event.target.files ?? [])], attachments.length);
          setAttachments((a) => attachAll(a, prepared));
          event.target.value = "";
        }}
      />
      <input
        ref={files}
        type="file"
        multiple
        hidden
        onChange={async (event) => {
          const prepared = await prepareFiles([...(event.target.files ?? [])], attachments.length);
          setAttachments((a) => attachAll(a, prepared));
          event.target.value = "";
        }}
      />
      {attachMenu.at && (
        <Menu
          at={{ x: attachMenu.at.x + 180, y: attachMenu.at.y - 120 }}
          onClose={attachMenu.close}
          items={[
            { label: "Photos", icon: <ImagePlus size={15} />, onSelect: () => photos.current?.click() },
            // Only a touch device has a camera the browser opens; elsewhere `capture` would be a second file picker.
            ...(finePointer() ? [] : [{ label: "Camera", icon: <Camera size={15} />, onSelect: () => camera.current?.click() }]),
            { label: "File", icon: <Paperclip size={15} />, onSelect: () => files.current?.click() },
          ]}
        />
      )}
    </div>
  );
}
