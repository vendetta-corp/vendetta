// What is behind a chat's agent, beside its chat on wide screens: tabs for its changes, plan, terminal, team and
// usage. Its state, host and model are in its info window. Narrow screens show the terminal in a dialog.
import { Eye, RotateCw } from "lucide-react";
import { type ReactNode, useEffect, useRef } from "react";
import { displayName } from "../kit/chatState";
import { outOfReach } from "../kit/rowLook";
import { type Inspection, type InspectorView, TERMINAL_PREFIX, store, useApp } from "../model/store";
import { Button, Dialog, Spinner, cx } from "./common";
import { ProgressList } from "./Progress";
import { TeamView } from "./TeamView";
import { UsagePanel } from "./Usage";
import { ChangesPane, useChangeRows } from "./InspectorChanges";

/** A read-only copy of an agent's terminal screen. */
export function TerminalView({ text, action }: { text: string; action?: ReactNode }) {
  const screen = text.startsWith(TERMINAL_PREFIX) && text.includes("\n") ? text.slice(text.indexOf("\n") + 1) : text;
  const ref = useRef<HTMLPreElement>(null);
  useEffect(() => {
    if (ref.current) ref.current.scrollTop = ref.current.scrollHeight;
  }, [screen]);
  return (
    <div className="terminal">
      <p className="terminal__note">
        <Eye size={13} aria-hidden /> Read-only snapshot of the agent's screen
        {action}
      </p>
      <pre ref={ref} tabIndex={0} aria-label="Terminal snapshot">
        {screen}
      </pre>
    </div>
  );
}

function InspectionBody({ inspection, action }: { inspection: Inspection; action?: ReactNode }) {
  if (inspection.reply) return <TerminalView text={inspection.reply.text} action={action} />;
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

export function Inspector({ topic }: { topic?: string }) {
  const info = useApp((s) => (topic ? s.view.topics[topic] : undefined));
  const name = useApp((s) => (info?.master ? "Master" : displayName(s.state, topic)));
  const inspection = useApp((s) => s.inspection);
  // Out of reach: it is read-only, and its terminal cannot be read.
  const away = useApp((s) => outOfReach(info, s.endpoints));
  const progress = useApp((s) => (topic ? s.state.progress[topic] : undefined));
  const mine = inspection && inspection.topic === topic ? inspection : undefined;
  const chosen = useApp((s) => s.inspectorView);
  const chosenHere = useApp((s) => s.inspectorViewIn === topic);
  const { rows: changes } = useChangeRows(topic ?? "", !!info?.manager);
  const hasPlan = !!progress;
  // The tab the owner chose stays as they move between chats, when this chat has it; else Changes when there are
  // changes, then Plan, then Usage. Changes picked in this chat stays, and says there are none.
  const offered = (v: InspectorView) => (v === "changes" ? changes.length > 0 || chosenHere : v === "plan" ? hasPlan : v === "team" ? !info?.master : v === "terminal" ? !away && !info?.headless : true);
  // A terminal asked for from anywhere (a starting agent's card) opens its tab.
  const view: InspectorView = mine && !info?.headless ? "terminal" : chosen && offered(chosen) ? chosen : changes.length ? "changes" : hasPlan ? "plan" : "usage";
  // Terminal reads the chat now shown.
  useEffect(() => {
    if (!topic || view !== "terminal") return;
    if (store.inspection?.topic !== topic) store.inspect(topic);
  }, [topic, view]);

  if (!topic || !info) {
    return (
      <aside className="inspector" aria-label="Details">
        <p className="inspector__root muted">This chat takes Vendetta's own commands: type / to see them.</p>
      </aside>
    );
  }
  return (
    <aside className="inspector" aria-label={`Details of ${name}`}>
      <div className="inspector__tabs" role="tablist" aria-label="Details">
        {(
          [
            ["changes", "Changes", changes.length > 1 ? changes.length : undefined],
            ["plan", "Plan", progress ? `${progress.summary.done}/${progress.summary.total}` : undefined],
            ["terminal", "Terminal", undefined],
            ["team", "Team", undefined],
            ["usage", "Usage", undefined],
          ] as const
        )
          .filter(([id]) => id === "changes" || id === "usage" || offered(id))
          .map(([id, label, count]) => (
            <button key={id} type="button" role="tab" aria-selected={view === id} className={cx("inspector__tab", view === id && "is-on")} onClick={() => store.showInspectorView(id, topic)}>
              {label}
              {count !== undefined && <span className="inspector__tab-count num">{count}</span>}
            </button>
          ))}
      </div>
      <div className={cx("inspector__pane", `inspector__pane--${view}`)} role="tabpanel" aria-label={view[0].toUpperCase() + view.slice(1)}>
        {view === "changes" && <ChangesPane rows={changes} own={name} />}
        {view === "plan" && progress && <ProgressList progress={progress} topic={topic} replyable={() => true} />}
        {view === "terminal" &&
          (mine ? (
            <InspectionBody inspection={mine} action={<Button variant="ghost" size="sm" label="Refresh" icon={<RotateCw size={14} />} onClick={() => store.inspect(topic)} />} />
          ) : (
            <div className="inspection-state" role="status">
              <Spinner /> Asking Vendetta
            </div>
          ))}
        {view === "team" && !info.master && <TeamView topic={topic} />}
        {view === "usage" && <UsagePanel topic={topic} />}
      </div>
    </aside>
  );
}
