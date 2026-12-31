// The message box: text with drafts, attachments, queue mode, and voice notes.
import { ArrowUp, Camera, Clock, ImagePlus, Info, ListPlus, Maximize2, Minimize2, Paperclip, Plus, Square, UsersRound, X } from "lucide-react";
import { type RefObject, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { pasteReaches, readPaste } from "../kit/clipboard";
import { type SlashCommand, matchCommands, slashQuery } from "../kit/commands";
import { GROUP_WORDS, type GroupView, asksNobody } from "../kit/group";
import { displayName, key as chatKey, quote } from "../kit/chatState";
import { type Mention, insertMention, mentionRefs, noteWarning, peopleNamed, photoName, photoNumbers, photoRefs, photoRemoved, typingMention } from "../kit/mentions";
import type { Message } from "../kit/models";
import type { NotePerson } from "../kit/wire";
import { contextFigure, contextLabel, permissionModeLabel } from "../kit/rust";
import { sharedNames } from "../kit/sharing";
import { Recorder, type VoiceNote } from "../model/recorder";
import { type Outgoing, type ProgressReply, type ReplyTarget, store, useApp } from "../model/store";
import { COMMAND_LIST, CommandPicker, commandOption } from "./Commands";
import { Button, Menu, cx, mod, useMenu } from "./common";
import { finePointer } from "./viewport";
import { ReplyQuote } from "./MessageRow";
import { ProgressItemQuote } from "./Progress";
import { PhotoEditor } from "./PhotoEditor";
import { FormatBar, RichField, type RichFieldHandle } from "./RichField";
import { useAgentFacts } from "./agentFacts";
import { contextLine, fill, percentOf } from "../kit/usage";
import { HintChip, focusComposerSoon, useHint, useHintsAllowed, useHintsShown, useShortcut } from "./shortcuts";
import { AttachmentTray, MAX_ATTACHMENTS, attachAll, prepareFiles } from "./composer/attachments";
import { MentionPicker, hasBar, nextProject, useMentions } from "./composer/mentions";
import { QuickVoiceNote, RecordingBar, VoiceButton, VoiceModeButton } from "./composer/voice";

export { AttachmentTray, QuickVoiceNote, RecordingBar, VoiceButton, attachAll, prepareFiles };

/** What the next turn runs on and how full the agent's context is: one button, which opens the agent's details over itself. */
function ComposerFacts({ topic, running, line, onDetails }: { topic: string; running: boolean; line: RefObject<HTMLButtonElement | null>; onDetails: () => void }) {
  const facts = useAgentFacts(topic, running);
  const mode = useApp((s) => s.state.topics[topic]?.permissionMode);
  if (!facts?.supported) return null;
  const percent = facts.context?.window ? percentOf(facts.context.used, facts.context.window) : undefined;
  const setting = [
    { part: "model", text: facts.model && (facts.model.name || facts.model.id) },
    { part: "effort", text: facts.model?.effort },
    { part: "mode", text: mode && permissionModeLabel(mode) },
  ].filter(({ text }) => text);
  if (!setting.length && percent === undefined) return null;
  const label = [...setting.map(({ text }) => text), ...(percent === undefined ? [] : [contextLabel(percent)])].join(", ");
  return (
    <button ref={line} type="button" className="composer__facts" aria-haspopup="dialog" aria-label={label} title={percent === undefined ? undefined : contextLine(facts.context)} onClick={onDetails}>
      {setting.length > 0 && (
        <span className="composer__setting">
          {setting.map(({ part, text }, i) => (
            <span key={part} className={`composer__${part}`}>
              {i > 0 && " · "}
              {text}
            </span>
          ))}
        </span>
      )}
      {percent !== undefined && (
        <span className="composer__context num" data-fill={fill(percent)}>
          {contextFigure(percent)}
        </span>
      )}
    </button>
  );
}

export function Composer({
  topic,
  replyTo,
  setReplyTo,
  progressReply,
  running,
  group,
  pending,
  clearPending,
  line,
  onDetails,
}: {
  topic?: string;
  replyTo?: Message;
  setReplyTo: (m?: Message) => void;
  /** The Progress item it replies to, in place of a message. */
  progressReply?: ProgressReply;
  /** The agent's turn runs: Send still sends now; Queue keeps a message for after the turn, and Stop ends it. */
  running: boolean;
  /** The chat is a group: @ names its agents, and only text and files go in it. */
  group?: GroupView;
  pending: Outgoing[];
  clearPending: () => void;
  /** Its model and context open the agent's details over what was pressed. */
  /** The line under the text, which opens its agent's details. */
  line: RefObject<HTMLButtonElement | null>;
  onDetails: () => void;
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
  const [dismissed, setDismissed] = useState<string | null>(null);
  /** A shared chat's other people, for @ mentions. */
  const [people, setPeople] = useState<NotePerson[]>([]);
  // Closed with Escape, the @ menu stays so while that @'s words go on; a text that lost them starts anew.
  if (dismissed !== null && !text.startsWith(dismissed)) setDismissed(null);
  const closed = dismissed !== null && !text.includes("@", dismissed.length);
  // A name ends what an @ types: one picked, a photo's, or a person's.
  const finished = () => [...mentioned.map((m) => m.name), ...photoNumbers(attachments).map(photoName), ...[...(group?.members ?? []), ...(group?.people ?? [])].map((m) => m.name), ...people.map((p) => p.display_name)];
  const term = before?.includes("@") && !recording && !closed ? typingMention(before, finished()) : undefined;
  const pickMention = (mention: Mention) => {
    if (before === null) return;
    // What changes is the @ word typed: it becomes the name, as typing it would.
    const head = insertMention(mention, before);
    let same = 0;
    while (same < before.length && same < head.length && before[same] === head[same]) same++;
    field.current?.replaceBefore(before.length - same, head.slice(same));
    // A photo shows as a chip; its reference comes from the text when it goes.
    // A person makes the message a note, and a group's agent is asked, from the text alone.
    if (mention.kind === "photo") field.current?.redraw();
    else if (mention.kind !== "person" && mention.kind !== "member") setMentioned((m) => [...m, mention]);
  };
  const mentions = useMentions(topic, term, attachments, people, group?.members, pickMention);

  // The agent's slash commands while a command name is typed; not in replies, which refuse them.
  const typingCommand = !!topic && !group && !replyTo && !progressReply && !recording && slashQuery(text) !== undefined;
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
  // A draft put in from outside, such as a page's Save as app, shows at once; so does its end, once the queue took it:
  // before the next key or press, which would send it again.
  const put = useApp((s) => (s.draftPut?.key === chatKey(topic) ? s.draftPut.n : 0));
  useLayoutEffect(() => {
    if (!put) return;
    const draft = store.draft(topic);
    setText(draft);
    if (!draft) setMentioned([]);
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
  const reply: ReplyTarget | undefined = replyTo?.row ?? replyTo?.id ?? progressReply;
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
  // Expand shows once the text takes more than one line.
  const [multiLine, setMultiLine] = useState(false);
  const focusHint = useHint("focusComposer");
  const hintsOn = useHintsAllowed();
  const hintsShown = useHintsShown();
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
  // One message for after this turn, never a mode: only while the turn runs, and only text. To an agent still starting, Send waits here by itself.
  const starting = useApp((s) => !!topic && !!s.state.topics[topic]?.start);
  const queues = running && !group && !starting && !!topic && !attachments.length && !!text.trim() && !noting;
  const interrupting = useApp((s) => !!topic && s.interrupting.has(topic));
  /** The draft is on its way to the queue: it goes once. */
  const queueing = useApp((s) => !!topic && s.queueing.has(topic));
  const stops = running && !!topic && !recording && !canSend;
  // The mic, while nothing is typed; it keeps its place through a recording.
  const speaks = recording || (voiceOn && !canSend && !group);
  /** What a group's owner should know before it goes: that it waits here, who else reads it, or that nobody will answer. */
  const nobody = group && !group.closed && canSend && !mentions && topic && asksNobody(store.state, topic, text, replyTo?.id);
  const groupSays = [group?.note, group?.readBy, nobody && GROUP_WORDS.asksNobody].filter(Boolean).join(" ");

  const send = () => {
    if (topic && store.queueing.has(topic)) return;
    if (noting) return void writeNote();
    if (!canSend) return;
    store.send(text, topic, reply, attachments, [...mentionRefs(text, mentioned), ...photoRefs(text, attachments)]);
    setText("");
    setExpanded(false);
    setMentioned([]);
    setAttachments([]);
    clearReply();
  };
  const enqueue = () => {
    if (topic) void store.queueDraft(topic, mentionRefs(text.trim(), mentioned));
  };

  const label = replyTo?.replyPrompt || replyTo?.question ? "Your answer" : topic ? "Message" : "Message Vendetta";
  // Who else reads what goes in a chat it shares.
  const readers = useApp((s) => (topic ? sharedNames(s.state.topics[topic]?.shares) : undefined));
  const placeholder = readers && label === "Message" ? `Message · ${readers} can read this chat` : label;

  // What the reply quotes, worked out as the message it replies to changes.
  const quoted = useMemo(() => replyTo && quote(store.state, replyTo), [replyTo]);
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
          {replyTo && quoted ? <ReplyQuote text={quoted.quote} from={quoted.quoteFrom} /> : progressReply && <ProgressItemQuote item={progressReply} />}
          <Button variant="ghost" size="sm" label="Cancel reply" icon={<X size={15} />} onClick={clearReply} />
        </div>
      )}
      {mentions && <MentionPicker menu={mentions} attachments={attachments} />}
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
      {noting && !recording && (
        <p className="composer__note" role="status">
          <UsersRound size={14} aria-hidden />
          <span>
            {noteWarning()}
            {noteHeld && <> {noteHeld}</>}
          </span>
        </p>
      )}
      {groupSays && (
        <p className="composer__note" role="status">
          {group?.note ? <Clock size={14} aria-hidden /> : <Info size={14} aria-hidden />}
          <span>{groupSays}</span>
        </p>
      )}
      <div className="composer__write">
        {recording ? (
          <RecordingBar recorder={recorder} cancelling={cancelling} />
        ) : (
          <>
            <RichField
              ref={field}
              className="composer__field"
              value={text}
              onChange={setText}
              placeholder={placeholder}
              label={label}
              aria-autocomplete={showsCommands ? "list" : undefined}
              aria-controls={showsCommands ? (commandMatches.length ? COMMAND_LIST : undefined) : mentions?.rows.length ? "mention-list" : undefined}
              aria-activedescendant={showsCommands ? (highlighted >= 0 ? commandOption(highlighted) : undefined) : mentions?.rows.length ? `mention-${mentions.active}` : undefined}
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
                if (mentions) {
                  const { rows, active } = mentions;
                  const count = rows.length;
                  const tab = event.key === "Tab" && !event.shiftKey && !event.ctrlKey && !event.metaKey && !event.altKey;
                  if (event.key === "Escape") {
                    event.preventDefault();
                    setDismissed(text);
                    return;
                  }
                  if (count && (event.key === "ArrowDown" || event.key === "ArrowUp")) {
                    event.preventDefault();
                    mentions.highlight((active + (event.key === "ArrowDown" ? 1 : count - 1)) % count);
                    return;
                  }
                  if (tab && hasBar(mentions)) {
                    event.preventDefault();
                    mentions.choose(nextProject(mentions));
                    return;
                  }
                  if (count && (tab || (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing))) {
                    event.preventDefault();
                    mentions.take(active);
                    return;
                  }
                }
                // Ctrl+Enter with nothing to send answers a waiting question: the shortcut takes it.
                if (event.key === "Enter" && (event.ctrlKey || event.metaKey) && !text.trim() && !attachments.length) return;
                if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) {
                  event.preventDefault();
                  if ((event.ctrlKey || event.metaKey) && topic && !noting && !group) enqueue();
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
            {/* In the box's top-right corner: Expand once the text is multi-line, Collapse full screen. */}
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
      </div>
      <div className={cx("composer__row", running && "is-running")}>
        {!recording && <Button variant="ghost" size="sm" label="Attach" icon={<Plus size={17} />} onClick={attachMenu.fromButton} className="composer__attach" />}
        {topic && !group && !recording && !noting && <ComposerFacts topic={topic} running={running} line={line} onDetails={onDetails} />}
        <span className="composer__gap" />
        {/* While Alt is held over an empty box: the key that reaches it from outside, or Esc that leaves it once inside. */}
        {!recording && !text && !expanded && hintsShown && (
          <span className="composer__hints">
            {focusHint && <HintChip keys={focusHint} className="composer__hint--away" />}
            <HintChip keys="Esc" className="composer__hint--in" />
          </span>
        )}
        {/* With text typed while the turn runs: the key that queues it, beside Queue. */}
        {!recording && queues && !expanded && hintsOn && (
          <span className="composer__hints composer__hints--queue">
            <HintChip keys={`${mod}+Enter`} />
          </span>
        )}
        {/* Nothing typed: talk instead, live or as a voice note. */}
        {!recording && !starting && !canSend && !group && <VoiceModeButton topic={topic} />}
        {speaks && <VoiceButton recorder={recorder} onNote={sendNote} cancelling={cancelling} setCancelling={setCancelling} />}
        {/* While the turn runs with text typed: Queue beside Send. */}
        {queues && !recording && (
          <button
            type="button"
            className="stop-button queue-button"
            onClick={enqueue}
            disabled={queueing}
            aria-label="Queue for after this turn"
            title={`Queue for after this turn (${mod}+Enter)`}
          >
            <ListPlus size={17} />
          </button>
        )}
        {/* At the end what ends the message or the turn: Send, or Stop while the turn runs with nothing typed (in the chat's menu too). */}
        {recording ? null : stops ? (
          <button type="button" className="stop-button" onClick={() => void store.interruptAgent(topic!)} disabled={interrupting} aria-label="Stop" title={group ? "Stop all: end what the agents do for the group" : "Stop: end the agent's turn"}>
            <Square size={13} fill="currentColor" />
          </button>
        ) : canSend ? (
          <button
            type="button"
            className="send-button"
            onClick={send}
            disabled={queueing || (noting && (!!noteHeld || writingNote))}
            aria-label={noting ? "Send note" : "Send"}
            title={noting ? (noteHeld ?? "Send to the people of this chat (Enter)") : topic && !group && !attachments.length ? `Send (Enter). Queue for after the turn with ${mod}+Enter` : "Send (Enter)"}
          >
            <ArrowUp size={18} />
          </button>
        ) : speaks ? null : (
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
