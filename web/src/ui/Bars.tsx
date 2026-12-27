// Lines around the chat: connection, find, the queue, and the listening player.
import { ChevronDown, ChevronUp, GripVertical, Lock, Pause, Pencil, Play, RotateCcw, RotateCw, Search, Server, SkipBack, Trash2, WifiOff, X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import type { MessageQueue, QueueItem } from "../kit/chatState";
import { queuedEdited, queuedShown } from "../kit/mentions";
import { clock } from "../kit/time";
import { apart } from "../model/apart";
import { placeHere } from "../model/servers";
import { Speaker } from "../model/speech";
import { store, useApp } from "../model/store";
import { Button, Dialog, Spinner, cx } from "./common";

/** The link when it is not online, as iOS words it: above the chat list and in a chat. */
export function ConnectionBanner() {
  const link = useApp((s) => s.link);
  const refreshing = useApp((s) => s.isRefreshing);
  const direct = useApp((s) => s.direct);
  const outdated = useApp((s) => s.workerOutdated);
  const shutOut = useApp((s) => s.shutOut);
  const misses = useApp((s) => s.misses);
  // A quick reconnect, as after a refresh or coming back to the page, shows nothing.
  const connecting = link.kind === "connecting";
  const [slow, setSlow] = useState(false);
  useEffect(() => {
    setSlow(false);
    if (!connecting) return;
    const timer = setTimeout(() => setSlow(true), 1500);
    return () => clearTimeout(timer);
  }, [connecting]);
  // A refresh asked for shows at once, until the full state arrives.
  if (refreshing && (link.kind === "online" || link.kind === "connecting"))
    return (
      <div className="banner" role="status">
        <Spinner size={14} label="Refreshing" /> Refreshing
      </div>
    );
  // The coordinator is not answering: a worker serves directly, until it is back.
  // An install replaced the worker's binary while it ran: it asks for a restart.
  if (link.kind === "online" && (direct || outdated))
    return (
      <>
        {direct && <DirectBanner name={direct.name} />}
        {outdated && <OutdatedBanner />}
      </>
    );
  if (link.kind === "online" || link.kind === "idle") return null;
  if (shutOut && link.kind !== "refused") return <ShutOutBanner host={shutOut} />;
  // Said until it answers, through each new try: one that was online may only have blinked.
  if (apart && link.kind !== "refused" && misses > (store.wasOnline ? 1 : 0))
    return (
      <button type="button" className="banner banner--button banner--error" onClick={() => store.showServers(true)}>
        <WifiOff size={14} aria-hidden /> Can't reach {placeHere()?.name} · choose another
      </button>
    );
  if (link.kind === "connecting")
    return slow ? (
      <div className="banner" role="status">
        <Spinner size={14} /> Connecting…
      </div>
    ) : null;
  if (link.kind === "waiting")
    return (
      <button type="button" className="banner banner--button" onClick={() => store.reconnectNow()}>
        <WifiOff size={14} aria-hidden /> {link.seconds < 2 ? "Reconnecting…" : "Offline · tap to retry"}
      </button>
    );
  return (
    <div className="banner banner--error" role="alert">
      <Lock size={14} aria-hidden /> {link.message}
    </div>
  );
}

/** What the owner does so that `host` takes this page. */
export function AllowPage({ host }: { host: string }) {
  return (
    <>
      <p>{host} answers, but refuses web pages from this address. Add it to the config there:</p>
      <pre>{`[plugins.app]\nweb_address = "${location.origin}"`}</pre>
      <p>
        With a coordinator, set it once in its <code>coordinator.toml</code>: this for its own app, and <code>settings.plugins.app.web_address</code> under <code>[[shared]]</code> for every computer.
      </p>
    </>
  );
}

/** A host that refuses this page's address, which says how to allow it when tapped. */
function ShutOutBanner({ host }: { host: string }) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <button type="button" className="banner banner--button banner--error" role="status" onClick={() => setOpen(true)}>
        <Lock size={14} aria-hidden /> {host} refuses this page · how to allow it
      </button>
      {open && (
        <Dialog title="Allow this page" onClose={() => setOpen(false)}>
          <AllowPage host={host} />
        </Dialog>
      )}
    </>
  );
}

/** "Direct to NAME", which says why when tapped, as iOS does. */
function DirectBanner({ name }: { name: string }) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <button type="button" className="banner banner--button" role="status" onClick={() => setOpen(true)}>
        <Server size={14} aria-hidden /> Direct to {name}
      </button>
      {open && (
        <Dialog title={`Direct to ${name}`} onClose={() => setOpen(false)}>
          <p>
            Your coordinator isn't answering, so this browser talks to {name} directly. It moves back once the coordinator answers.
          </p>
        </Dialog>
      )}
    </>
  );
}

/** "Restart the worker", which says how when tapped, as iOS does. */
function OutdatedBanner() {
  const [open, setOpen] = useState(false);
  return (
    <>
      <button type="button" className="banner banner--button banner--error" role="status" onClick={() => setOpen(true)}>
        <RotateCw size={14} aria-hidden /> Restart the worker: it runs the old build
      </button>
      {open && (
        <Dialog title="Restart the worker" onClose={() => setOpen(false)}>
          <p>
            Vendetta was updated while the worker ran, so it still runs the old build. Restart it on your computer, on Linux with <code>systemctl --user restart vendetta-notify</code>, on a Mac with <code>launchctl kickstart -k gui/$(id -u)/dev.vendetta.notify</code>
          </p>
        </Dialog>
      )}
    </>
  );
}

/** Search within one chat: how many messages match, and stepping between them. */
export function FindBar({ query, setQuery, count, index, move, done }: { query: string; setQuery: (q: string) => void; count: number; index: number; move: (step: number) => void; done: () => void }) {
  const field = useRef<HTMLInputElement>(null);
  useEffect(() => field.current?.focus(), []);
  return (
    <div className="find" role="search">
      <Search size={15} aria-hidden />
      <input
        ref={field}
        value={query}
        onChange={(e) => setQuery(e.target.value)}
        placeholder="Search in chat"
        aria-label="Search in chat"
        onKeyDown={(e) => {
          if (e.key === "Enter") move(e.shiftKey ? 1 : -1);
          if (e.key === "Escape") done();
        }}
      />
      <span className="find__count num" aria-live="polite">
        {query.trim().length >= 2 ? (count ? `${index + 1} of ${count}` : "No matches") : ""}
      </span>
      <Button variant="ghost" size="sm" label="Older match" icon={<ChevronUp size={16} />} onClick={() => move(-1)} disabled={!count} />
      <Button variant="ghost" size="sm" label="Newer match" icon={<ChevronDown size={16} />} onClick={() => move(1)} disabled={!count} />
      <Button variant="ghost" size="sm" label="Close search" icon={<X size={16} />} onClick={done} />
    </div>
  );
}

export function Dots() {
  return (
    <span className="dots" aria-hidden>
      <span />
      <span />
      <span />
    </span>
  );
}

/** The chat's queue: drag to reorder, edit in place, remove, resume, or clear. */
export function QueueDialog({ topic, onClose }: { topic: string; onClose: () => void }) {
  const queue = useApp((s) => s.state.queues[topic]) as MessageQueue | undefined;
  const dropped = useApp((s) => s.state.droppedQueues[topic]) as QueueItem[] | undefined;
  const [editing, setEditing] = useState<string | null>(null);
  const [draft, setDraft] = useState("");
  const [dragging, setDragging] = useState<string | null>(null);
  /** The change waiting for Vendetta, as "<action>:<item>". */
  const [pending, setPending] = useState<string | null>(null);
  const change = async (action: string, fields: { id?: string; text?: string; index?: number } = {}) => {
    setPending(`${action}:${fields.id ?? ""}`);
    await store.queue(action, topic, fields);
    setPending(null);
  };
  const busy = (action: string, id = "") => pending === `${action}:${id}`;
  const items = queue?.items ?? [];
  return (
    <Dialog
      title="Queue"
      onClose={onClose}
      footer={
        items.length > 0 ? (
          <Button variant="danger" icon={<Trash2 size={15} />} onClick={() => change("clear")} busy={busy("clear")}>
            Clear queue
          </Button>
        ) : undefined
      }
    >
      {queue?.paused && (
        <div className="notice notice--warning">
          <p>A queued message was refused, so the queue stopped.</p>
          <Button size="sm" onClick={() => change("resume")} busy={busy("resume")}>
            Resume queue
          </Button>
        </div>
      )}
      {queue?.sending && <p className="muted small">A queued message is with the agent; the next waits for its turn to end.</p>}
      <p className="section-label">Sent in order, each after the agent's turn ends</p>
      {items.length === 0 && <p className="muted">Nothing is waiting.</p>}
      <ol className="queue-list">
        {items.map((item, index) => (
          <li
            key={item.id}
            className={cx("queue-item", dragging === item.id && "is-dragging")}
            draggable={editing !== item.id}
            onDragStart={(e) => {
              setDragging(item.id);
              e.dataTransfer.effectAllowed = "move";
            }}
            onDragEnd={() => setDragging(null)}
            onDragOver={(e) => e.preventDefault()}
            onDrop={(e) => {
              e.preventDefault();
              if (dragging && dragging !== item.id) change("move", { id: dragging, index });
              setDragging(null);
            }}
          >
            <GripVertical size={15} className="queue-item__grip" aria-hidden />
            {editing === item.id ? (
              <form
                className="queue-item__edit"
                onSubmit={(e) => {
                  e.preventDefault();
                  // The agent still gets the references for the names the edit keeps.
                  if (draft.trim()) change("edit", { id: item.id, text: queuedEdited(item.text, draft.trim()) });
                  setEditing(null);
                }}
              >
                <textarea value={draft} onChange={(e) => setDraft(e.target.value)} autoFocus rows={3} aria-label="Queued message" />
                <div className="row-actions">
                  <Button size="sm" onClick={() => setEditing(null)}>
                    Cancel
                  </Button>
                  <Button size="sm" variant="primary" type="submit">
                    Save
                  </Button>
                </div>
              </form>
            ) : (
              <>
                <span className="queue-item__text">{queuedShown(item.text)}</span>
                {busy("edit", item.id) && <Spinner size={13} label="Saving" />}
                <span className="row-actions">
                  <Button variant="ghost" size="sm" label="Move up" icon={<ChevronUp size={15} />} disabled={index === 0} onClick={() => change("move", { id: item.id, index: index - 1 })} />
                  <Button variant="ghost" size="sm" label="Move down" icon={<ChevronDown size={15} />} disabled={index === items.length - 1} onClick={() => change("move", { id: item.id, index: index + 1 })} />
                  <Button
                    variant="ghost"
                    size="sm"
                    label="Edit"
                    icon={<Pencil size={15} />}
                    onClick={() => {
                      setDraft(queuedShown(item.text));
                      setEditing(item.id);
                    }}
                  />
                  <Button variant="ghost" size="sm" label="Remove" icon={<Trash2 size={15} />} onClick={() => change("remove", { id: item.id })} busy={busy("remove", item.id)} />
                </span>
              </>
            )}
          </li>
        ))}
      </ol>
      {dropped && dropped.length > 0 && (
        <div className="notice">
          <p className="section-label">Lost when Vendetta restarted. These were never sent.</p>
          <ul className="dropped">
            {dropped.map((item) => (
              <li key={item.id}>{queuedShown(item.text)}</li>
            ))}
          </ul>
          <div className="row-actions">
            <Button size="sm" variant="primary" onClick={() => store.restoreDropped(topic, true)}>
              Queue them again
            </Button>
            <Button size="sm" variant="danger" onClick={() => store.restoreDropped(topic, false)}>
              Discard
            </Button>
          </div>
        </div>
      )}
    </Dialog>
  );
}

/** The response being read aloud: what it reads, where it is, and the controls. */
export function ListenBar() {
  const s = useApp((x) => x.version);
  void s;
  const speaker = store.speaker;
  const current = speaker.current;
  const [scrub, setScrub] = useState<number | null>(null);
  if (!current) return null;
  const progress = scrub ?? speaker.progress;
  return (
    <div className="listen" role="region" aria-label="Reading aloud">
      <div className="listen__head">
        <span className={cx("eq", (speaker.paused || speaker.loading) && "is-paused")} aria-hidden>
          <span />
          <span />
          <span />
        </span>
        <div className="listen__titles">
          <strong>{speaker.loading ? "Preparing the voice" : "Reading aloud"}</strong>
          <span>{current.text}</span>
        </div>
        <Button variant="ghost" size="sm" label="Stop" icon={<X size={16} />} onClick={() => speaker.stop()} />
      </div>
      {speaker.seekable && speaker.duration ? (
        <div className="listen__scrub">
          <input
            type="range"
            min={0}
            max={1000}
            value={Math.round(progress * 1000)}
            aria-label="Position"
            onChange={(e) => setScrub(Number(e.target.value) / 1000)}
            onPointerUp={() => {
              if (scrub !== null) speaker.seek(scrub);
              setScrub(null);
            }}
            onKeyUp={() => {
              if (scrub !== null) speaker.seek(scrub);
              setScrub(null);
            }}
          />
          <span className="num">{clock(progress * speaker.duration)}</span>
          <span className="num">-{clock(speaker.duration * (1 - progress))}</span>
        </div>
      ) : (
        <div className="listen__progress" role="progressbar" aria-valuemin={0} aria-valuemax={100} aria-valuenow={Math.round(progress * 100)}>
          <span className={cx(speaker.loading && "is-loading")} style={{ transform: `scaleX(${speaker.loading ? 1 : progress})` }} />
        </div>
      )}
      <div className="listen__controls">
        <Button variant="ghost" label={speaker.seekable ? "Back 15 seconds" : "From the start"} icon={speaker.seekable ? <RotateCcw size={18} /> : <SkipBack size={18} />} onClick={() => (speaker.seekable ? speaker.skip(-15) : speaker.replay())} />
        <Button variant="primary" className="listen__play" label={speaker.paused ? "Play" : "Pause"} icon={speaker.paused ? <Play size={18} /> : <Pause size={18} />} onClick={() => speaker.togglePause()} disabled={speaker.loading} />
        <Button variant="ghost" label="Forward 15 seconds" icon={<RotateCw size={18} />} onClick={() => speaker.skip(15)} disabled={!speaker.seekable} />
        <button type="button" className="rate num" onClick={() => speaker.cycleRate()} aria-label={`Speed ${speaker.rate} times`}>
          {speaker.rate}×
        </button>
      </div>
    </div>
  );
}

export { Speaker };
