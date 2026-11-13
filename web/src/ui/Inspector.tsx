// The agent beside its chat on wide screens: status, terminal, plan, queue,
// and photos. Narrow screens show status and terminal in a dialog.
import { AudioLines, Eye, Info, ListOrdered, RotateCw, SquareTerminal, StopCircle, Users } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import { displayName } from "../kit/chatState";
import { displayed, isStatus, machineDown, stateLabel } from "../kit/models";
import { queuedShown } from "../kit/mentions";
import { formatMoment } from "../kit/time";
import { type Inspection, TERMINAL_PREFIX, store, useApp } from "../model/store";
import { QueueDialog } from "./Bars";
import { Avatar, Button, ChatMark, RuledRow, RuledTable, StateDot, StateGlyph, type Confirmation, ConfirmDialog, DeletesIn, Dialog, EphemeralMark, KeptMark, MachineMark, MutedMark, Spinner, TeamTags, useBlobUrl } from "./common";
import { isVideo } from "../kit/media";
import { chatMedia, openMedia } from "../model/viewer";
import { VideoThumb } from "./Video";
import { PlanView } from "./MessageRow";
import { TeamView } from "./TeamView";
import { UsagePanel } from "./Usage";

/** A read-only copy of an agent's terminal screen. */
export function TerminalView({ text }: { text: string }) {
  const screen = text.startsWith(TERMINAL_PREFIX) && text.includes("\n") ? text.slice(text.indexOf("\n") + 1) : text;
  const ref = useRef<HTMLPreElement>(null);
  useEffect(() => {
    if (ref.current) ref.current.scrollTop = ref.current.scrollHeight;
  }, [screen]);
  return (
    <div className="terminal">
      <p className="terminal__note">
        <Eye size={13} aria-hidden /> Read-only snapshot of the agent’s screen
      </p>
      <pre ref={ref} tabIndex={0} aria-label="Terminal snapshot">
        {screen}
      </pre>
    </div>
  );
}

function InspectionBody({ inspection }: { inspection: Inspection }) {
  const topic = useApp((s) => (inspection.topic ? s.view.topics[inspection.topic] : undefined));
  if (inspection.reply) {
    return inspection.kind === "terminal" ? (
      <TerminalView text={inspection.reply.text} />
    ) : (
      <div className="status-reply">
        {topic && (
          <p className="status-reply__state">
            <StateDot state={topic.state} size={10} /> {stateLabel[topic.state]}
          </p>
        )}
        <p className="plain">{inspection.reply.text}</p>
      </div>
    );
  }
  if (inspection.failed) {
    return (
      <div className="inspection-state">
        <p>{inspection.failed}</p>
        <Button size="sm" onClick={() => store.inspect(inspection.kind, inspection.topic)}>
          Try again
        </Button>
      </div>
    );
  }
  return (
    <div className="inspection-state" role="status">
      <Spinner /> Asking Muxscope
    </div>
  );
}

export function InspectionDialog() {
  const inspection = useApp((s) => s.inspection);
  if (!inspection) return null;
  return (
    <Dialog
      title={inspection.kind === "status" ? "Status" : "Terminal"}
      onClose={() => store.closeInspection()}
      wide={inspection.kind === "terminal"}
      footer={
        <Button size="sm" icon={<RotateCw size={14} />} onClick={() => store.inspect(inspection.kind, inspection.topic)} disabled={!inspection.reply && !inspection.failed}>
          Refresh
        </Button>
      }
    >
      <InspectionBody inspection={inspection} />
    </Dialog>
  );
}

function Thumb({ id, onOpen }: { id: string; onOpen: () => void }) {
  const { url } = useBlobUrl(id);
  return (
    <button type="button" className="thumb" onClick={onOpen} disabled={!url} aria-label="Open photo">
      {url ? <img src={url} alt="" loading="lazy" /> : <Spinner size={14} />}
    </button>
  );
}

export function Inspector({ topic }: { topic?: string }) {
  const info = useApp((s) => (topic ? s.view.topics[topic] : undefined));
  const list = useApp((s) => s.state.messages[topic ?? ""]);
  const project = useApp((s) => (info?.group ? s.state.groups[info.group]?.name : undefined));
  const name = useApp((s) => (info?.master ? "Master" : displayName(s.state, topic)));
  const voiceOn = useApp((s) => s.state.transcription);
  const inspection = useApp((s) => s.inspection);
  const queue = useApp((s) => (topic ? s.state.queues[topic] : undefined));
  const stopping = useApp((s) => !!topic && s.stopping.has(topic));
  const [queueOpen, setQueueOpen] = useState(false);
  const [confirm, setConfirm] = useState<Confirmation>();
  const gallery = useMemo(() => chatMedia(list ?? [], topic), [list, topic]);
  const status = useMemo(() => {
    if (info?.state !== "running") return undefined;
    const expanded = (list ?? []).slice(-20).flatMap((m) => displayed(m));
    return [...expanded].reverse().find(isStatus);
  }, [list, info?.state]);
  const plan = status?.plan;
  const mine = inspection && inspection.topic === topic ? inspection : undefined;
  const view = useApp((s) => s.inspectorView);
  // The view stays as the owner moves between chats: Status and Terminal read the chat now shown.
  useEffect(() => {
    if (!topic || (view !== "status" && view !== "terminal")) return;
    const now = store.inspection;
    if (now?.topic !== topic || now.kind !== view) store.inspect(view, topic);
  }, [topic, view]);
  const latest = list?.[list.length - 1];

  if (!topic || !info) {
    return (
      <aside className="inspector" aria-label="Details">
        <div className="inspector__card">
          <Avatar name="Muxscope" size={36} />
          <div>
            <h2>Muxscope</h2>
            <p className="muted small">The root chat takes Muxscope’s own commands.</p>
          </div>
        </div>
      </aside>
    );
  }
  return (
    <aside className="inspector" aria-label={`About ${name}`}>
      <div className="inspector__card">
        <ChatMark master={info.master} state={info.state} avatar={info.avatar} dim={machineDown(info.machine)} />
        <div className="inspector__who">
          <h2>
            {name}
            <MachineMark machine={info.machine} />
            {info.muted && <MutedMark />}
            {info.kept && <KeptMark />}
            {info.ephemeral && <EphemeralMark />}
          </h2>
          <p className="muted small">
            <TeamTags topic={topic} opens className="line-tag" />
            {project ?? (info.master ? "Your personal agent" : "No project")}
          </p>
        </div>
      </div>
      <RuledTable className="inspector__facts">
        <RuledRow label="State">
          <span className="state-text">
            <StateGlyph state={info.state} size={8} /> {stateLabel[info.state]}
            <DeletesIn deletesMs={info.deletesMs} />
          </span>
        </RuledRow>
        {latest && (
          <RuledRow label="Last message" mono>
            {formatMoment(new Date(latest.ts))}
          </RuledRow>
        )}
        {queue && (
          <RuledRow label="Queued" mono>
            {queue.items.length}
          </RuledRow>
        )}
      </RuledTable>
      <div className="inspector__actions">
        <Button size="sm" icon={<Info size={15} />} onClick={() => store.showInspectorView("status", topic)} pressed={view === "status"}>
          Status
        </Button>
        <Button size="sm" icon={<SquareTerminal size={15} />} onClick={() => store.showInspectorView("terminal", topic)} pressed={view === "terminal"}>
          Terminal
        </Button>
        {!info.master && (
          <Button size="sm" icon={<Users size={15} />} onClick={() => store.showInspectorView(view === "team" ? undefined : "team", topic)} pressed={view === "team"}>
            Team
          </Button>
        )}
        {voiceOn && (
          <Button size="sm" icon={<AudioLines size={15} />} onClick={() => store.startVoiceMode(topic)}>
            Voice
          </Button>
        )}
        {info.state !== "exited" && (
          <Button
            size="sm"
            icon={<StopCircle size={15} />}
            busy={stopping}
            onClick={() =>
              setConfirm({
                title: "Stop this agent?",
                message: "The agent process exits; its conversation is kept and resumes with your next prompt or from History.",
                confirm: "Stop agent",
                danger: true,
                onConfirm: () => void store.stopAgent(topic),
              })
            }
          >
            Stop
          </Button>
        )}
      </div>
      {view === "team" && !info.master && (
        <section className="inspector__section" aria-label="Team">
          <header>
            <h3>Team</h3>
            <Button variant="ghost" size="sm" label="Close" icon={<span aria-hidden>×</span>} onClick={() => store.showInspectorView(undefined)} />
          </header>
          <TeamView topic={topic} />
        </section>
      )}
      {mine && (
        <section className="inspector__section">
          <header>
            <h3>{mine.kind === "status" ? "Status" : "Terminal"}</h3>
            <Button variant="ghost" size="sm" label="Refresh" icon={<RotateCw size={14} />} onClick={() => store.inspect(mine.kind, topic)} disabled={!mine.reply && !mine.failed} />
            <Button variant="ghost" size="sm" label="Close" icon={<span aria-hidden>×</span>} onClick={() => store.closeInspection()} />
          </header>
          <InspectionBody inspection={mine} />
        </section>
      )}
      {plan && (
        <section className="inspector__section">
          <header>
            <h3>Plan</h3>
          </header>
          <PlanView plan={plan} />
        </section>
      )}
      {queue && (
        <section className="inspector__section">
          <header>
            <h3>Queue</h3>
            <Button variant="ghost" size="sm" icon={<ListOrdered size={14} />} onClick={() => setQueueOpen(true)}>
              Edit
            </Button>
          </header>
          {queue.items.length ? (
            <ol className="inspector__queue">
              {queue.items.map((item) => (
                <li key={item.id}>{queuedShown(item.text)}</li>
              ))}
            </ol>
          ) : (
            <p className="muted small">{queue.paused ? "Paused." : "Sending the last queued message."}</p>
          )}
        </section>
      )}
      <UsagePanel topic={topic} />
      <section className="inspector__section">
        <header>
          <h3>Photos and Videos</h3>
          <span className="muted small num">{gallery.length || ""}</span>
        </header>
        {gallery.length ? (
          <div className="thumbs">
            {gallery
              .slice(-12)
              .reverse()
              .map((item) =>
                isVideo(item.blob) ? (
                  <VideoThumb key={item.id} blob={item.blob} onOpen={() => openMedia({ items: gallery, start: item.id })} />
                ) : (
                  <Thumb key={item.id} id={item.id} onOpen={() => openMedia({ items: gallery, start: item.id })} />
                ),
              )}
          </div>
        ) : (
          <p className="muted small">Photos and videos sent in this chat appear here.</p>
        )}
      </section>
      {queueOpen && <QueueDialog topic={topic} onClose={() => setQueueOpen(false)} />}
      {confirm && <ConfirmDialog confirmation={confirm} onClose={() => setConfirm(undefined)} />}
    </aside>
  );
}
