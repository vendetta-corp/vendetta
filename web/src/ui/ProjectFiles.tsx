// A project's muxscope.toml on its page: whether its folder is trusted, why it
// is invalid, what a trusted file added waiting for approval, and every agent it
// declares, nested in its declared team, with Start where it is paused or failed.
import { CalendarClock, Check, FileCode2, Play, ShieldCheck } from "lucide-react";
import { shortPath } from "../kit/launch";
import { type AgentState, type Topic } from "../kit/models";
import { type DeclaredAgent, type ProjectFile, DECLARED_LABEL, agentLine, awaitsApproval, canStart, canTrust, declaredTree, pendingLine, reasonText, scheduleLine } from "../kit/projectFiles";
import type { PendingItem } from "../kit/wire";
import { store, useApp } from "../model/store";
import { Avatar, Button, type Confirmation, cx } from "./common";

const FILE_LABEL: Record<ProjectFile["state"], string> = { untrusted: "Waiting for trust", invalid: "Invalid", missing: "Missing", trusted: "Trusted" };

/** Trusting starts every agent and adds every schedule the file declares, as the hash it carries names them. */
export function trustConfirmation(file: ProjectFile): Confirmation {
  return {
    title: `Trust ${shortPath(file.folder)}?`,
    items: [...file.agents.map((a) => agentLine(a, file.agents)), ...file.schedules.map(scheduleLine)],
    message: "Its agents start and keep running, and its schedules are added. Later edits to them apply without asking; anything the file adds afterwards waits for your approval.",
    confirm: "Trust folder",
    onConfirm: () => void store.trustProject(file, true),
  };
}

/** Approving starts the one agent, or adds the one schedule, the file added since it was trusted. */
export function approveConfirmation(file: ProjectFile, item: PendingItem): Confirmation {
  return {
    title: `Approve ${item.id}?`,
    items: [pendingLine(item, file.agents)],
    message: item.kind === "agent" ? `It was added to ${shortPath(file.folder)}/muxscope.toml since you trusted the folder. Approving starts it, and it keeps running.` : `It was added to ${shortPath(file.folder)}/muxscope.toml since you trusted the folder. Approving adds it to the scheduler.`,
    confirm: "Approve",
    onConfirm: () => void store.approveProjectItem(file, item.kind, item.id),
  };
}

export function untrustConfirmation(file: ProjectFile): Confirmation {
  return {
    title: `Stop trusting ${shortPath(file.folder)}?`,
    message: "Muxscope stops managing the file: its agents keep running as ordinary agents, and its schedules are removed. Trusting it again picks up the same conversations.",
    confirm: "Untrust",
    danger: true,
    onConfirm: () => void store.trustProject(file, false),
  };
}

/** What a file's state means for the owner, beside its state. */
function fileNote(file: ProjectFile): string | undefined {
  switch (file.state) {
    case "untrusted":
      // Nobody trusts a file that does not check.
      return file.error ? "It does not check. Fix the file first: only then can you trust this folder." : "Nothing in it runs until you trust this folder.";
    case "invalid":
      return "Nothing changed from it: what it declared runs on as it was.";
    case "missing":
      return "The file is gone or empty, as a branch switch leaves it: what it declared runs on as it was.";
    default:
      return undefined;
  }
}

export function ProjectFileCard({ file, onConfirm }: { file: ProjectFile; onConfirm: (c: Confirmation) => void }) {
  const busy = useApp((s) => s.fileBusy.has(file.folder));
  const note = fileNote(file);
  const pendingSchedules = file.pending.filter((p) => p.kind === "schedule");
  return (
    <section className={cx("project-group", "project-file", `is-${file.state}`)} aria-label={`muxscope.toml in ${shortPath(file.folder)}`}>
      <header className="project-file__head">
        <h2>
          <FileCode2 size={14} aria-hidden /> muxscope.toml
        </h2>
        <span className="project-file__folder mono" title={file.folder}>
          {shortPath(file.folder)}
        </span>
        <span className={cx("project-file__state", file.error && "is-alarm")}>{file.state === "untrusted" && file.error ? "Untrusted, invalid" : FILE_LABEL[file.state]}</span>
        <span className="screen__spacer" />
        {canTrust(file) && (
          <Button size="sm" variant="primary" icon={<ShieldCheck size={14} />} busy={busy} onClick={() => onConfirm(trustConfirmation(file))}>
            Trust
          </Button>
        )}
        {file.trusted && (
          <Button size="sm" variant="ghost" busy={busy} onClick={() => onConfirm(untrustConfirmation(file))}>
            Untrust
          </Button>
        )}
      </header>
      {note && <p className="muted small">{note}</p>}
      {file.error && <p className="project-file__error mono small">{file.error}</p>}
      {file.agents.length > 0 && (
        <div className="list" aria-label="Declared agents">
          {declaredTree(file.agents).map(({ agent, depth }) => (
            <DeclaredRow key={agent.id} file={file} agent={agent} depth={depth} onConfirm={onConfirm} />
          ))}
        </div>
      )}
      {pendingSchedules.map((p) => (
        <PendingSchedule key={p.id} file={file} item={p} onConfirm={onConfirm} />
      ))}
      {file.schedules.length > 0 && (
        <a className="project-file__schedules small" href={`#/schedules/${encodeURIComponent(file.project)}`}>
          <CalendarClock size={13} aria-hidden /> Schedules from the file: <span className="mono">{file.schedules.map((x) => x.id).join(", ")}</span>
        </a>
      )}
    </section>
  );
}

/** A declared agent's state on a row: its chat's state while it has one, else what the file's state reads as. */
function rowState(agent: DeclaredAgent, topic?: Topic): AgentState {
  if (topic) return topic.state;
  return agent.state === "starting" || agent.state === "waiting" ? "starting" : agent.state === "running" ? "unknown" : "exited";
}

function DeclaredRow({ file, agent, depth, onConfirm }: { file: ProjectFile; agent: DeclaredAgent; depth: number; onConfirm: (c: Confirmation) => void }) {
  const topic = useApp((s) => Object.values(s.state.topics).find((t) => t.declared?.folder === file.folder && t.declared.id === agent.id));
  const busy = useApp((s) => s.fileBusy.has(`${file.folder} agent:${agent.id}`));
  const name = agent.name ?? agent.id;
  const why = reasonText(agent.reason);
  const approve = file.state === "trusted" && awaitsApproval(file, agent);
  const pending = file.pending.find((p) => p.kind === "agent" && p.id === agent.id) ?? { kind: "agent", id: agent.id, agent };
  const state = rowState(agent, topic);
  const body = (
    <>
      <Avatar name={name} state={state} avatar={topic?.avatar} size={28} dim={!topic || topic.state === "exited"} />
      <span className="row__body">
        <span className="row__top">
          <span className="row__title">{name}</span>
          <span className="row__id mono muted">{agent.id}</span>
        </span>
        <span className="row__bottom">
          <span className={cx("row__subtitle", agent.state === "failed" && "is-alarm")}>
            {DECLARED_LABEL[agent.state]}
            {why ? `: ${why}` : ""}
          </span>
        </span>
      </span>
    </>
  );
  return (
    <div className={cx("row", "declared-row", depth > 0 && "row--member")} style={depth > 0 ? ({ "--depth": depth } as React.CSSProperties) : undefined} data-depth={depth || undefined} data-declared={agent.id}>
      {topic ? (
        <a className="row__link declared-row__open" href={`#/topic/${encodeURIComponent(topic.id)}`} title="Open its chat">
          {body}
        </a>
      ) : (
        <span className="row__link declared-row__open">{body}</span>
      )}
      {approve && (
        <Button size="sm" icon={<Check size={14} />} busy={busy} onClick={() => onConfirm(approveConfirmation(file, pending))}>
          Approve
        </Button>
      )}
      {!approve && canStart(agent) && (
        <Button size="sm" icon={<Play size={14} />} busy={busy} onClick={() => void store.startDeclared(file.folder, agent.id, name)}>
          Start
        </Button>
      )}
    </div>
  );
}

function PendingSchedule({ file, item, onConfirm }: { file: ProjectFile; item: PendingItem; onConfirm: (c: Confirmation) => void }) {
  const id = item.id;
  const busy = useApp((s) => s.fileBusy.has(`${file.folder} schedule:${id}`));
  return (
    <div className="project-file__pending">
      <CalendarClock size={14} aria-hidden />
      <span>
        Schedule <span className="mono">{id}</span> was added since you trusted the file and waits for your approval.
      </span>
      <Button size="sm" icon={<Check size={14} />} busy={busy} onClick={() => onConfirm(approveConfirmation(file, item))}>
        Approve
      </Button>
    </div>
  );
}
