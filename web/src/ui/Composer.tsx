// The message box: text with drafts, attachments, queue mode, and voice notes.
import { ArrowUp, AudioLines, ChevronLeft, ChevronUp, FileText, ImagePlus, ListPlus, Lock, LockOpen, Mic, Paperclip, Plus, Trash2, X } from "lucide-react";
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import type { Message } from "../kit/models";
import { clock } from "../kit/time";
import { Recorder } from "../model/recorder";
import { type Outgoing, store, useApp } from "../model/store";
import { Button, Menu, cx, mod, useMenu } from "./common";
import { ReplyQuote } from "./MessageRow";

const MAX_PHOTO = 8 * 1024 * 1024;
const MAX_DOCUMENT = 20 * 1024 * 1024;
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

export async function prepareFiles(files: File[], have: number): Promise<Outgoing[]> {
  const out: Outgoing[] = [];
  for (const file of files.slice(0, Math.max(0, MAX_ATTACHMENTS - have))) {
    try {
      if (file.type.startsWith("image/") && file.type !== "image/svg+xml" && file.type !== "image/gif") out.push(await preparePhoto(file));
      else if (file.size > MAX_DOCUMENT) store.showToast(`${file.name} is over 20 MB.`, true);
      else out.push({ kind: "document", mime: file.type || "application/octet-stream", data: file, fileName: file.name });
    } catch (error) {
      store.showToast(error instanceof Error ? error.message : "That file could not be attached.", true);
    }
  }
  if (files.length > MAX_ATTACHMENTS - have) store.showToast("Up to ten attachments at once.", true);
  return out;
}

function AttachmentTray({ attachments, onRemove }: { attachments: Outgoing[]; onRemove: (index: number) => void }) {
  const [urls, setUrls] = useState<string[]>([]);
  useEffect(() => {
    const made = attachments.map((a) => (a.kind === "photo" ? URL.createObjectURL(a.data) : ""));
    setUrls(made);
    return () => made.forEach((u) => u && URL.revokeObjectURL(u));
  }, [attachments]);
  return (
    <div className="tray" aria-label="Attachments">
      {attachments.map((a, i) => (
        <div className="tray__item" key={i}>
          {a.kind === "photo" && urls[i] ? (
            <img src={urls[i]} alt="" />
          ) : (
            <span className="tray__file">
              <FileText size={20} aria-hidden />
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

/** Talk instead of typing, and, in agent chats, queue sends for after the agent's turn. */
export function ComposerModes({ topic, queueMode, setQueueMode, compact }: { topic?: string; queueMode: boolean; setQueueMode: (value: boolean) => void; compact?: boolean }) {
  return (
    <div className={cx("modes", compact && "modes--compact")}>
      <Button size="sm" variant="ghost" icon={<AudioLines size={15} />} onClick={() => store.startVoiceMode(topic)} title="Talk with the agent and hear its replies" label={compact ? "Voice mode" : undefined}>
        {compact ? undefined : "Voice"}
      </Button>
      {topic && (
        <Button
          size="sm"
          variant="ghost"
          className={cx("mode-queue", queueMode && "is-on")}
          pressed={queueMode}
          icon={<ListPlus size={15} />}
          onClick={() => setQueueMode(!queueMode)}
          title="Sends wait until the agent’s turn ends"
          label={compact ? (queueMode ? "Queue on" : "Queue") : undefined}
        >
          {compact ? undefined : queueMode ? "Queue on" : "Queue"}
        </Button>
      )}
    </div>
  );
}

/** Hold to record and release to send; slide left to cancel, or up to lock and keep recording hands-free. */
function VoiceButton({ recorder, onNote, cancelling, setCancelling }: { recorder: Recorder; onNote: (note: NonNullable<ReturnType<Recorder["finish"]>>) => void; cancelling: boolean; setCancelling: (v: boolean) => void }) {
  const press = useRef<{ began: number; x: number; y: number; sendsLocked: boolean; settled: boolean } | null>(null);
  const [lift, setLift] = useState(0);
  const [holding, setHolding] = useState(false);
  const level = useApp(() => recorder.level);
  const locked = useApp(() => recorder.locked);

  const begin = async (lock: boolean) => {
    if (!(await recorder.start())) {
      if (press.current) press.current.settled = true;
      setHolding(false);
      store.showToast("Microphone access is needed for voice notes.", true);
      return;
    }
    if (lock) {
      recorder.locked = true;
      store.changed();
    }
  };
  const sendLocked = () => {
    const note = recorder.finish();
    if (note) onNote(note);
    else store.showToast("Too short to send.", true);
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
          if (!current || current.sendsLocked || current.settled || !recorder.active) return;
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
            const note = recorder.finish();
            if (note) onNote(note);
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

function RecordingBar({ recorder, cancelling }: { recorder: Recorder; cancelling: boolean }) {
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

export function Composer({
  topic,
  replyTo,
  setReplyTo,
  queueMode,
  setQueueMode,
  showsModes,
  pending,
  clearPending,
}: {
  topic?: string;
  replyTo?: Message;
  setReplyTo: (m?: Message) => void;
  queueMode: boolean;
  setQueueMode: (v: boolean) => void;
  showsModes: boolean;
  pending: Outgoing[];
  clearPending: () => void;
}) {
  const [text, setText] = useState(() => store.draft(topic));
  const [attachments, setAttachments] = useState<Outgoing[]>([]);
  const [cancelling, setCancelling] = useState(false);
  const recorderRef = useRef<Recorder>(null);
  if (!recorderRef.current) {
    recorderRef.current = new Recorder();
    recorderRef.current.onChange = () => store.changed();
  }
  const recorder = recorderRef.current;
  const recording = useApp(() => recorder.active);
  const limit = useApp(() => recorder.limitReached);
  const insert = useApp((s) => s.composerInsert);
  const field = useRef<HTMLTextAreaElement>(null);
  const files = useRef<HTMLInputElement>(null);
  const photos = useRef<HTMLInputElement>(null);
  const attachMenu = useMenu();
  const sendMenu = useMenu();

  useEffect(() => {
    setText(store.draft(topic));
    setAttachments([]);
    return () => {
      recorder.finish(true);
    };
  }, [topic, recorder]);
  useEffect(() => store.setDraft(text, topic), [text, topic]);
  useEffect(() => {
    if (pending.length) {
      setAttachments((current) => [...current, ...pending].slice(0, MAX_ATTACHMENTS));
      clearPending();
      field.current?.focus();
    }
  }, [pending, clearPending]);
  useEffect(() => {
    if (replyTo) field.current?.focus();
  }, [replyTo]);
  const insertSeq = useRef(insert?.seq ?? 0);
  useEffect(() => {
    if (!insert || insert.seq === insertSeq.current || insert.topic !== topic) return;
    insertSeq.current = insert.seq;
    setText((current) => (current.trim() ? `${current.trimEnd()}\n${insert.text}` : insert.text));
    field.current?.focus();
  }, [insert, topic]);
  useLayoutEffect(() => {
    const el = field.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${Math.min(el.scrollHeight, 220)}px`;
  }, [text, recording]);

  const sendNote = useCallback(
    (note: NonNullable<ReturnType<Recorder["finish"]>>) => {
      store.sendVoice(topic, note, replyTo?.id);
      setReplyTo(undefined);
    },
    [topic, replyTo, setReplyTo],
  );
  useEffect(() => {
    if (!limit) return;
    const note = recorder.finish();
    if (note) sendNote(note);
  }, [limit, recorder, sendNote]);

  const canSend = !!text.trim() || attachments.length > 0;
  const queues = queueMode && !attachments.length && !!topic;

  const send = () => {
    if (!canSend) return;
    store.send(text, topic, replyTo?.id, attachments);
    setText("");
    setAttachments([]);
    setReplyTo(undefined);
  };
  const enqueue = async () => {
    if (!topic) return;
    const queued = text.trim();
    if (!queued) return;
    setText("");
    if (!(await store.queue("add", topic, { text: queued }))) setText(queued);
  };

  const placeholder = replyTo?.replyPrompt ? "Your answer" : queueMode ? "Queue for after this turn" : topic ? "Message" : "Message Muxscope";

  return (
    <div className="composer">
      {replyTo && (
        <div className="composer__reply">
          <ReplyQuote message={replyTo} />
          <Button variant="ghost" size="sm" label="Cancel reply" icon={<X size={15} />} onClick={() => setReplyTo(undefined)} />
        </div>
      )}
      {attachments.length > 0 && <AttachmentTray attachments={attachments} onRemove={(i) => setAttachments((a) => a.filter((_, j) => j !== i))} />}
      <div className="composer__row">
        {recording ? (
          <RecordingBar recorder={recorder} cancelling={cancelling} />
        ) : (
          <>
            <Button variant="ghost" label="Attach" icon={<Plus size={20} />} onClick={attachMenu.fromButton} className="composer__attach" />
            <textarea
              ref={field}
              className="composer__field"
              rows={1}
              value={text}
              placeholder={placeholder}
              aria-label={placeholder}
              onChange={(event) => setText(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) {
                  event.preventDefault();
                  if (queues || ((event.ctrlKey || event.metaKey) && topic)) enqueue();
                  else send();
                }
                if (event.key === "Escape" && replyTo) setReplyTo(undefined);
              }}
              onPaste={async (event) => {
                const pasted = [...event.clipboardData.files];
                if (!pasted.length) return;
                event.preventDefault();
                const prepared = await prepareFiles(pasted, attachments.length);
                setAttachments((a) => [...a, ...prepared]);
              }}
            />
            {showsModes && <ComposerModes topic={topic} queueMode={queueMode} setQueueMode={setQueueMode} />}
          </>
        )}
        {canSend && !recording ? (
          <button
            type="button"
            className={cx("send-button", queues && "is-queue")}
            onClick={queues ? enqueue : send}
            onContextMenu={topic && !attachments.length ? sendMenu.fromContext : undefined}
            aria-label={queues ? "Add to queue" : "Send"}
            title={queues ? "Add to queue (Enter)" : `Send (Enter). ${topic ? `Queue with ${mod}+Enter` : ""}`}
          >
            {queues ? <ListPlus size={18} /> : <ArrowUp size={18} />}
          </button>
        ) : (
          <VoiceButton recorder={recorder} onNote={sendNote} cancelling={cancelling} setCancelling={setCancelling} />
        )}
      </div>
      <input
        ref={photos}
        type="file"
        accept="image/*"
        multiple
        hidden
        onChange={async (event) => {
          const prepared = await prepareFiles([...(event.target.files ?? [])], attachments.length);
          setAttachments((a) => [...a, ...prepared]);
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
          setAttachments((a) => [...a, ...prepared]);
          event.target.value = "";
        }}
      />
      {attachMenu.at && (
        <Menu
          at={{ x: attachMenu.at.x + 180, y: attachMenu.at.y - 120 }}
          onClose={attachMenu.close}
          items={[
            { label: "Photos", icon: <ImagePlus size={15} />, onSelect: () => photos.current?.click() },
            { label: "File", icon: <Paperclip size={15} />, onSelect: () => files.current?.click() },
          ]}
        />
      )}
      {sendMenu.at && (
        <Menu
          at={sendMenu.at}
          onClose={sendMenu.close}
          items={[
            { label: "Send now", icon: <ArrowUp size={15} />, onSelect: send },
            { label: "Add to queue", icon: <ListPlus size={15} />, onSelect: enqueue },
          ]}
        />
      )}
    </div>
  );
}
