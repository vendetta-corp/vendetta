// The agent beside its chat on wide screens: status, terminal, Progress, queue,
// and photos. Narrow screens show status and terminal in a dialog.
import { isManager } from "../kit/teams";
import { AudioLines, Eye, ListOrdered, OctagonX, RefreshCw, RotateCw, SquareTerminal, StopCircle, Users } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import { displayName } from "../kit/chatState";
import { sandboxDown, stateLabel, topicPlace, unreachableWorker } from "../kit/models";
import { StartStatus } from "./Start";
import { queuedShown } from "../kit/mentions";
import { formatMoment } from "../kit/time";
import { type Inspection, TERMINAL_PREFIX, store, useApp, voiceModeOn } from "../model/store";
import { QueueDialog } from "./Bars";
import { Avatar, Button, ChatMark, RuledRow, RuledTable, StateGlyph, type Confirmation, ConfirmDialog, DeletesIn, Dialog, EphemeralMark, KeptMark, LimitedWords, SandboxMark, MutedMark, Spinner, TeamTags, useBlobUrl } from "./common";
import { isVideo } from "../kit/media";
import { chatMedia, openMedia } from "../model/viewer";
import { VideoThumb } from "./Video";
import { ProgressList } from "./Progress";
import { TeamView } from "./TeamView";
import { UsagePanel } from "./Usage";
import { InspectorChanges } from "./InspectorChanges";
import { forceStopConfirmation, restartAgent, restartable, useStopControl } from "./chatActions";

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
  if (inspection.reply) return <TerminalView text={inspection.reply.text} />;
  if (inspection.failed) {
    return (
      <div className="inspection-state">
        <p>{inspection.failed}</p>
        <Button size="sm" onClick={() => store.inspect(inspection.topic)}>
          Try again
        </Button>
      </div>
    );
  }
  return (
    <div className="inspection-state" role="status">
      <Spinner /> Asking Vendetta
    </div>
  );
}

export function InspectionDialog() {
  const inspection = useApp((s) => s.inspection);
  if (!inspection) return null;
  return (
    <Dialog
      title="Terminal"
      onClose={() => store.closeInspection()}
      wide
      footer={
        <Button size="sm" icon={<RotateCw size={14} />} onClick={() => store.inspect(inspection.topic)} disabled={!inspection.reply && !inspection.failed}>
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
  const voiceOn = useApp(voiceModeOn);
  const inspection = useApp((s) => s.inspection);
  const queue = useApp((s) => (topic ? s.state.queues[topic] : undefined));
  const stopping = useApp((s) => !!topic && s.stopping.has(topic));
  const forcing = useApp((s) => !!topic && s.forceStopping.has(topic));
  const stopControl = useStopControl(info?.stoppingMs);
  const restarting = useApp((s) => !!topic && s.restarting.has(topic));
  // Another worker's out of reach: its last state is no longer known, and it is read-only.
  const away = useApp((s) => !!unreachableWorker(info, s.endpoints));
  const place = info ? topicPlace(info) : undefined;
  const [queueOpen, setQueueOpen] = useState(false);
  const [confirm, setConfirm] = useState<Confirmation>();
  const gallery = useMemo(() => chatMedia(list ?? [], topic), [list, topic]);
  const progress = useApp((s) => (topic ? s.state.progress[topic] : undefined));
  const mine = inspection && inspection.topic === topic ? inspection : undefined;
  const view = useApp((s) => s.inspectorView);
  // The view stays as the owner moves between chats: Terminal reads the chat now shown.
  useEffect(() => {
    if (!topic || view !== "terminal") return;
    if (store.inspection?.topic !== topic) store.inspect(topic);
  }, [topic, view]);
  const latest = list?.[list.length - 1];

  if (!topic || !info) {
    return (
      <aside className="inspector" aria-label="Details">
        <div className="inspector__card">
          <Avatar name="Vendetta" size={36} />
          <div>
            <h2>Vendetta</h2>
            <p className="muted small">The root chat takes Vendetta’s own commands.</p>
          </div>
        </div>
      </aside>
    );
  }
  return (
    <aside className="inspector" aria-label={`About ${name}`}>
      <div className="inspector__card">
        <ChatMark master={info.master} state={info.state} avatar={info.avatar} team={isManager(info)} dim={sandboxDown(info.sandbox)} />
        <div className="inspector__who">
          <h2>
            {name}
            <SandboxMark sandbox={info.sandbox} />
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
            {away ? (
              "Unreachable"
            ) : info.start ? (
              <StartStatus start={info.start} />
            ) : (
              <>
                <StateGlyph state={info.state} size={8} /> {info.state === "limited" ? <LimitedWords resetsMs={info.limitResetsMs} /> : stateLabel[info.state]}
              </>
            )}
            {!info.start && <DeletesIn deletesMs={info.deletesMs} />}
          </span>
        </RuledRow>
        {place && (
          <RuledRow label="Runs on">
            <span data-testid="inspector-place">{place.full}</span>
          </RuledRow>
        )}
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
        {!away && (
          <Button size="sm" icon={<SquareTerminal size={15} />} onClick={() => store.showInspectorView("terminal", topic)} pressed={view === "terminal"}>
            Terminal
          </Button>
        )}
        {/* Showing the team only reads it, so another worker's read-only chat keeps it. */}
        {!info.master && (
          <Button size="sm" icon={<Users size={15} />} onClick={() => store.showInspectorView(view === "team" ? undefined : "team", topic)} pressed={view === "team"}>
            Team
          </Button>
        )}
        {voiceOn && !info.start && !away && (
          <Button size="sm" icon={<AudioLines size={15} />} onClick={() => store.startVoiceMode(topic)}>
            Voice
          </Button>
        )}
        {restartable(info, away) && (
          <Button size="sm" icon={<RefreshCw size={15} />} busy={restarting} onClick={() => void restartAgent(topic!, setConfirm)}>
            Restart
          </Button>
        )}
        {info.state !== "exited" && !info.start && !away && stopControl.phase === "stopping" && (
          <Button size="sm" icon={<StopCircle size={15} />} disabled>
            {stopControl.label}
          </Button>
        )}
        {info.state !== "exited" && !info.start && !away && stopControl.phase === "force_stop" && (
          <Button size="sm" variant="danger" icon={<OctagonX size={15} />} busy={forcing} onClick={() => setConfirm(forceStopConfirmation(topic!))}>
            {stopControl.label}
          </Button>
        )}
        {info.state !== "exited" && !info.start && !away && stopControl.phase === "stop" && (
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
            <h3>Terminal</h3>
            <Button variant="ghost" size="sm" label="Refresh" icon={<RotateCw size={14} />} onClick={() => store.inspect(topic)} disabled={!mine.reply && !mine.failed} />
            <Button variant="ghost" size="sm" label="Close" icon={<span aria-hidden>×</span>} onClick={() => store.closeInspection()} />
          </header>
          <InspectionBody inspection={mine} />
        </section>
      )}
      {progress && topic && (
        <section className="inspector__section">
          <header>
            <h3>Progress</h3>
            <span className="num muted">
              {progress.summary.done}/{progress.summary.total}
            </span>
          </header>
          <ProgressList progress={progress} topic={topic} replyable={() => true} />
        </section>
      )}
      {!info.master && <InspectorChanges topic={topic} manager={!!info.manager} />}
      {queue && (
        <section className="inspector__section">
          <header>
            <h3>Queue</h3>
            {!away && <Button variant="ghost" size="sm" icon={<ListOrdered size={14} />} onClick={() => setQueueOpen(true)}>
              Edit
            </Button>}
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
