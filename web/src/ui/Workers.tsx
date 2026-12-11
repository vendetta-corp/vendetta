// Settings → Workers (docs/app-protocol.md, "Workers"): each of the coordinator's workers with its
// name, OS, and icon; the admin picks an icon from the built-in set or any one emoji.
import { Check } from "lucide-react";
import { useState } from "react";
import type { WorkerAddress } from "../kit/connect";
import { builtInIcon, osName, workerIcon, workerIconTitle, workerIconValid, workerIcons } from "../kit/workers";
import { store, useApp } from "../model/store";
import { Button, Dialog, SectionLabel, WorkerGlyph, cx } from "./common";

/** The coordinator's workers, shown on a fleet only. */
export function WorkersPanel() {
  const workers = useApp((s) => s.workerList);
  const paired = useApp((s) => s.pairedWorker);
  const admin = useApp((s) => !!s.state.admin);
  const [editing, setEditing] = useState<string>();
  if (!workers.length) return null;
  const worker = workers.find((w) => w.id === editing);
  return (
    <section className="panel" aria-label="Workers">
      <SectionLabel title="Workers" />
      {workers.map((w) => (
        <div key={w.id} className="setting worker-row" data-worker={w.name}>
          <span className="worker-row__icon" role="img" aria-label={`Icon ${workerIconTitle(workerIcon(w))}`}>
            <WorkerGlyph icon={workerIcon(w)} size={18} />
          </span>
          <span className="setting__text">
            <strong>{w.name}</strong>
            <span className="small muted">{[osName(w.os), w.id === paired ? "This app's worker" : undefined].filter(Boolean).join(" · ")}</span>
          </span>
          <span className={cx("small", w.state === "linked" ? "muted" : "tone-alarm-text")}>{w.state === "linked" ? "Linked" : "Unreachable"}</span>
          {admin && (
            <Button size="sm" onClick={() => setEditing(w.id)} title={`Change ${w.name}'s icon`}>
              Icon…
            </Button>
          )}
        </div>
      ))}
      {admin && <p className="small muted worker-note">Chats show their worker's icon on their rows and headers.</p>}
      {worker && <WorkerIconDialog worker={worker} onClose={() => setEditing(undefined)} />}
    </section>
  );
}

/** Picks a worker's icon: a built-in one, any one emoji, or its OS's default. */
function WorkerIconDialog({ worker, onClose }: { worker: WorkerAddress; onClose: () => void }) {
  const [emoji, setEmoji] = useState("");
  const [saving, setSaving] = useState<string | null>();
  const [refused, setRefused] = useState<string>();
  const typed = emoji.trim();
  // Built-in names go through their own buttons.
  const emojiOk = !!typed && !builtInIcon(typed) && workerIconValid(typed);
  const current = worker.icon ?? null;
  const save = async (icon: string | null) => {
    setSaving(icon);
    setRefused(undefined);
    const problem = await store.setWorkerIcon(worker.id, icon);
    setSaving(undefined);
    if (problem) setRefused(problem);
    else onClose();
  };
  const busy = saving !== undefined;
  const fallback = workerIcon({ os: worker.os });
  return (
    <Dialog title={`${worker.name}'s icon`} onClose={onClose}>
      <div className="worker-icons" role="radiogroup" aria-label="Icon">
        {workerIcons().map((icon) => (
          <button
            key={icon}
            type="button"
            role="radio"
            aria-checked={current === icon}
            className={cx("worker-icons__choice", current === icon && "is-selected")}
            disabled={busy}
            onClick={() => void save(icon)}
          >
            <WorkerGlyph icon={icon} size={18} />
            <span>{workerIconTitle(icon)}</span>
            {current === icon && <Check size={14} aria-hidden />}
          </button>
        ))}
      </div>
      <div className="field">
        <span className="field__label">Emoji</span>
        <span className="worker-emoji">
          <input value={emoji} onChange={(e) => (setEmoji(e.target.value), setRefused(undefined))} onKeyDown={(e) => e.key === "Enter" && emojiOk && void save(typed)} placeholder="One emoji" aria-label="Emoji" spellCheck={false} autoComplete="off" />
          <Button size="sm" disabled={!emojiOk || busy} busy={busy && saving === typed} onClick={() => void save(typed)}>
            Use
          </Button>
        </span>
        {typed && !emojiOk && <span className="field__help is-error">Type a single emoji.</span>}
      </div>
      {current !== null && (
        <Button size="sm" disabled={busy} busy={busy && saving === null} icon={<WorkerGlyph icon={fallback} size={14} />} onClick={() => void save(null)}>
          Default for {osName(worker.os) ?? "its OS"}
        </Button>
      )}
      {refused && (
        <p className="small tone-alarm-text" role="alert">
          {refused}
        </p>
      )}
    </Dialog>
  );
}
