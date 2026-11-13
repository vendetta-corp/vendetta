// A project's muxscope.toml on its page: whether its folder is trusted, why it
// is invalid, what a trusted file added waiting for approval, and every agent it
// declares, nested in its declared team, with Start where it is paused or failed.
import { CalendarClock, Check, ChevronDown, FileCode2, Play, ShieldCheck } from "lucide-react";
import { useRef, useState } from "react";
import { shortPath } from "../kit/launch";
import { type AgentState, type Topic } from "../kit/models";
import {
  type DeclaredAgent,
  type ProjectFile,
  DECLARED_LABEL,
  agentLine,
  agentSetup,
  awaitsApproval,
  canStart,
  canTrust,
  declaredTree,
  fileNeedsOwner,
  fileState,
  fileStateLine,
  pendingCount,
  pendingLine,
  reasonText,
  scheduleLine,
  scheduleTarget,
  scheduleWhen,
} from "../kit/projectFiles";
import type { PendingItem } from "../kit/wire";
import { store, useApp } from "../model/store";
import { Button, ChatMark, Chip, type Confirmation, Dialog, RuledRow, RuledTable, SectionLabel, cx } from "./common";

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

/** Trust, Untrust, or neither, as the file's trust allows. */
function TrustActions({ file, onConfirm }: { file: ProjectFile; onConfirm: (c: Confirmation) => void }) {
  const busy = useApp((s) => s.fileBusy.has(file.folder));
  return (
    <>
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
    </>
  );
}

export function ProjectFileCard({ file, onConfirm }: { file: ProjectFile; onConfirm: (c: Confirmation) => void }) {
  const chosen = useApp((s) => s.foldedFiles[file.folder]);
  const [info, setInfo] = useState(false);
  // Open while it waits on the owner, and kept open for this visit once shown so: acting on it never folds it away.
  const needed = useRef(false);
  if (fileNeedsOwner(file)) needed.current = true;
  const folded = chosen ?? !needed.current;
  const note = fileNote(file);
  const pending = pendingCount(file);
  const pendingSchedules = file.pending.filter((p) => p.kind === "schedule");
  const pendingAgents = file.state === "trusted" ? file.pending.filter((p) => p.kind === "agent") : [];
  const superseded = file.agents.filter((a) => a.state === "superseded");
  const where = shortPath(file.folder);
  return (
    <section className={cx("project-group", "project-file", `is-${file.state}`, folded && "is-folded")} aria-label={`muxscope.toml in ${where}`}>
      <header className="project-file__head">
        <button
          type="button"
          className="icon-button project-file__fold"
          aria-expanded={!folded}
          aria-label={folded ? `Show muxscope.toml in ${where}` : `Fold muxscope.toml in ${where}`}
          onClick={() => store.setFileFolded(file.folder, !folded)}
        >
          <ChevronDown size={14} className={cx("project__chevron", folded && "is-folded")} aria-hidden />
        </button>
        <h2>
          <button type="button" className="project-file__about" aria-haspopup="dialog" title="About this file" onClick={() => setInfo(true)}>
            <FileCode2 size={14} aria-hidden />
            <span className="project-file__name">muxscope.toml</span>
            {!folded && (
              <span className="project-file__folder mono" title={file.folder}>
                {where}
              </span>
            )}
            <Chip className={cx("project-file__state", file.error && "is-alarm")}>{fileState(file)}</Chip>
            {pending && <span className="project-file__count">· {pending}</span>}
          </button>
        </h2>
        <span className="screen__spacer" />
        {!folded && <TrustActions file={file} onConfirm={onConfirm} />}
      </header>
      {!folded && (
        <>
          {note && <p className="muted small">{note}</p>}
          {file.error && <p className="project-file__error mono small">{file.error}</p>}
          {/* What waits for the owner, and agents it no longer manages; the rest show among the project's agents, as on iOS. */}
          {pendingAgents.map((p) => (
            <PendingAgent key={p.id} file={file} item={p} onConfirm={onConfirm} />
          ))}
          {pendingSchedules.map((p) => (
            <PendingSchedule key={p.id} file={file} item={p} onConfirm={onConfirm} />
          ))}
          {superseded.length > 0 && (
            <ul className="project-file__superseded small" aria-label="No longer managed">
              {superseded.map((a) => (
                <li key={a.id}>
                  <span>{a.name ?? a.id}</span> <span className="muted">{DECLARED_LABEL[a.state]}{reasonText(a.reason) ? `: ${reasonText(a.reason)}` : ""}</span>
                </li>
              ))}
            </ul>
          )}
          {file.schedules.length > 0 && (
            <a className="project-file__schedules small" href={`#/schedules/${encodeURIComponent(file.project)}`}>
              <CalendarClock size={13} aria-hidden /> Schedules from the file: <span className="mono">{file.schedules.map((x) => x.id).join(", ")}</span>
            </a>
          )}
        </>
      )}
      {info && (
        <ProjectFileInfo
          file={file}
          onClose={() => setInfo(false)}
          onConfirm={(c) => {
            setInfo(false);
            onConfirm(c);
          }}
        />
      )}
    </section>
  );
}

/** Everything the app knows of one project file: where it is, what its state means, and what it declares. */
export function ProjectFileInfo({ file, onClose, onConfirm }: { file: ProjectFile; onClose: () => void; onConfirm: (c: Confirmation) => void }) {
  const note = fileNote(file);
  const byId = new Map(file.agents.map((a) => [a.id, a]));
  return (
    <Dialog title={`muxscope.toml in ${shortPath(file.folder)}`} onClose={onClose} wide className="file-info" footer={<TrustActions file={file} onConfirm={onConfirm} />}>
      <RuledTable className="file-info__facts">
        <RuledRow label="Project">{file.project}</RuledRow>
        <RuledRow label="Folder" mono>
          {file.folder}
        </RuledRow>
        <RuledRow label="State">
          <span className={cx(file.error && "is-alarm")}>{fileStateLine(file)}</span>
        </RuledRow>
      </RuledTable>
      {(note ?? STATE_MEANING[file.state]) && <p className="file-info__note muted small">{note ?? STATE_MEANING[file.state]}</p>}
      {file.error && (
        <section className="file-info__section" aria-label="Error">
          <SectionLabel as="h3" title="Error" />
          <pre className="project-file__error mono small">{file.error}</pre>
        </section>
      )}
      <section className="file-info__section" aria-label="Agents">
        <SectionLabel as="h3" title={<>Agents <span className="num">{file.agents.length}</span></>} />
        {file.agents.length ? (
          <ul className="file-info__list">
            {declaredTree(file.agents).map(({ agent }) => {
              const why = reasonText(agent.reason);
              const manager = agent.manager ? byId.get(agent.manager) : undefined;
              return (
                <li key={agent.id} data-declared={agent.id}>
                  <span className="file-info__line">
                    <strong>{agent.name ?? agent.id}</strong> <span className="mono muted">{agent.id}</span>
                    <span className="screen__spacer" />
                    <span className={cx("file-info__state", agent.state === "failed" && "is-alarm")}>
                      {DECLARED_LABEL[agent.state]}
                      {why ? `: ${why}` : ""}
                    </span>
                  </span>
                  <span className="file-info__detail muted">
                    {agentSetup(agent)}
                    {agent.manages && " · manages a team"}
                    {agent.manager && ` · in ${manager?.name ?? agent.manager}’s team`}
                  </span>
                </li>
              );
            })}
          </ul>
        ) : (
          <p className="muted small">It declares no agents.</p>
        )}
      </section>
      <section className="file-info__section" aria-label="Schedules">
        <SectionLabel as="h3" title={<>Schedules <span className="num">{file.schedules.length}</span></>} />
        {file.schedules.length ? (
          <ul className="file-info__list">
            {file.schedules.map((schedule) => (
              <li key={schedule.id} data-schedule={schedule.id}>
                <span className="file-info__line">
                  <strong className="mono">{schedule.id}</strong>
                </span>
                <span className="file-info__detail">{scheduleWhen(schedule)}</span>
                <span className="file-info__detail muted">{scheduleTarget(schedule)}</span>
                {schedule.cwd && <span className="file-info__detail mono muted">{schedule.cwd}</span>}
              </li>
            ))}
          </ul>
        ) : (
          <p className="muted small">It declares no schedules.</p>
        )}
      </section>
      {file.pending.length > 0 && (
        <section className="file-info__section" aria-label="Awaiting approval">
          <SectionLabel as="h3" title={<>Awaiting approval <span className="num">{file.pending.length}</span></>} />
          <ul className="file-info__list">
            {file.pending.map((item) => (
              <li key={`${item.kind}:${item.id}`} className="file-info__pending">
                <span className="file-info__detail">{pendingLine(item, file.agents)}</span>
                {file.state === "trusted" && <ApproveButton file={file} item={item} onConfirm={onConfirm} />}
              </li>
            ))}
          </ul>
        </section>
      )}
      <p className="file-info__about muted small">
        Trusting the folder runs what its file declares and keeps it in step with later edits; anything added afterwards waits for your approval. The file is edited in the repository, not here.
      </p>
    </Dialog>
  );
}

/** What a state means where the file's own note says nothing. */
const STATE_MEANING: Partial<Record<ProjectFile["state"], string>> = {
  trusted: "Its agents run and its schedules are in the scheduler, kept in step with the file.",
};

function ApproveButton({ file, item, onConfirm }: { file: ProjectFile; item: PendingItem; onConfirm: (c: Confirmation) => void }) {
  const busy = useApp((s) => s.fileBusy.has(`${file.folder} ${item.kind}:${item.id}`));
  return (
    <Button size="sm" icon={<Check size={14} />} busy={busy} onClick={() => onConfirm(approveConfirmation(file, item))}>
      Approve
    </Button>
  );
}

/** A declared agent's state on a row: its chat's state while it has one, else what the file's state reads as. */
function rowState(agent: DeclaredAgent, topic?: Topic): AgentState {
  if (topic) return topic.state;
  return agent.state === "starting" || agent.state === "waiting" ? "starting" : agent.state === "running" ? "unknown" : "exited";
}

export function DeclaredRow({ file, agent, depth, onConfirm }: { file: ProjectFile; agent: DeclaredAgent; depth: number; onConfirm: (c: Confirmation) => void }) {
  const topic = useApp((s) => Object.values(s.state.topics).find((t) => t.declared?.folder === file.folder && t.declared.id === agent.id));
  const busy = useApp((s) => s.fileBusy.has(`${file.folder} agent:${agent.id}`));
  const name = agent.name ?? agent.id;
  const why = reasonText(agent.reason);
  const approve = file.state === "trusted" && awaitsApproval(file, agent);
  const pending = file.pending.find((p) => p.kind === "agent" && p.id === agent.id) ?? { kind: "agent", id: agent.id, agent };
  const state = rowState(agent, topic);
  const body = (
    <>
      <ChatMark state={state} avatar={topic?.avatar} dim={!topic || topic.state === "exited"} />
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

function PendingAgent({ file, item, onConfirm }: { file: ProjectFile; item: PendingItem; onConfirm: (c: Confirmation) => void }) {
  const busy = useApp((s) => s.fileBusy.has(`${file.folder} agent:${item.id}`));
  return (
    <div className="project-file__pending">
      <Play size={14} aria-hidden />
      <span>{pendingLine(item, file.agents)}</span>
      <Button size="sm" icon={<Check size={14} />} busy={busy} onClick={() => onConfirm(approveConfirmation(file, item))}>
        Approve
      </Button>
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
