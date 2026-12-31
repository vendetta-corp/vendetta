// A project's vendetta.toml on its page: one line with its state, its details in a dialog
// (trust, why it is invalid, what waits for approval, what it declares), and the rows of
// declared agents no chat shows, with Start where one is paused or failed.
import { Check, ChevronRight, Play, TriangleAlert } from "lucide-react";
import { useState } from "react";
import { shortPath } from "../kit/launch";
import type { AgentState } from "../kit/models";
import {
  type DeclaredAgent,
  type ProjectFile,
  DECLARED_LABEL,
  agentSetup,
  fileView,
  placeholderId,
  awaitsApproval,
  canStart,
  canTrust,
  fileKey,
  fileState,
  fileStateLine,
  fileWhere,
  pendingLine,
  reasonText,
  scheduleTarget,
  scheduleWhen,
} from "../kit/projectFiles";
import type { PendingItem } from "../kit/wire";
import { store, useApp } from "../model/store";
import { Button, ChatPicture, type Confirmation, DeclaredMark, Dialog, MutedMark, PlaceLine, RuledRow, RuledTable, SectionLabel, StateGlyph, cx, usePlace, useShown } from "./common";
import { TeamFoldButton, type TeamProps } from "./TopicRow";

/** The worker a decision about a file takes effect on, in a fleet. */
const runsOn = (file: ProjectFile): string => (file.worker ? `It runs on ${file.worker}. ` : "");

/** Trusting starts every agent, adds every schedule, and applies every workflow the file names, as the hash it carries has them. */
export function trustConfirmation(file: ProjectFile): Confirmation {
  return {
    title: `Trust ${file.project}?`,
    items: fileView(file)?.trust_summary,
    message: `${runsOn(file)}Its agents start and keep running, and its schedules are added. Later edits to them apply without asking; anything the file adds afterwards waits for your approval.`,
    confirm: "Trust project",
    onConfirm: () => void store.trustProject(file, true),
  };
}

const APPROVING: Record<string, string> = {
  agent: "Approving starts it, and it keeps running.",
  schedule: "Approving adds it to the scheduler.",
  workflow: "Approving applies it to the file's agents.",
};

/** Approving starts the one agent, adds the one schedule, or applies the one workflow the file added since it was trusted. */
export function approveConfirmation(file: ProjectFile, item: PendingItem): Confirmation {
  return {
    title: `Approve ${item.id}?`,
    items: [pendingLine(item, file.agents)],
    message: `It was added to ${shortPath(file.folder)}/vendetta.toml${file.worker ? ` on ${file.worker}` : ""} since you trusted the project. ${APPROVING[item.kind] ?? ""}`,
    confirm: "Approve",
    onConfirm: () => void store.approveProjectItem(file, item.kind, item.id),
  };
}

export function untrustConfirmation(file: ProjectFile): Confirmation {
  return {
    title: `Stop trusting ${file.project}?`,
    message: `${runsOn(file)}Vendetta stops managing the file: its agents keep running as ordinary agents, and its schedules are removed. Trusting it again picks up the same conversations.`,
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
      return file.error ? "It does not check. Fix the file first: only then can you trust this project." : "Nothing in it runs until you trust this project.";
    case "invalid":
      return "Nothing changed from it: what it declared runs on as it was.";
    case "missing":
      return "The file is gone or empty, as a branch switch leaves it: what it declared runs on as it was.";
    default:
      return undefined;
  }
}

/** The file in one line: what it declares and its state, and at the end what waits for the owner. It opens the file's details. */
export function ProjectFileLine({ file, folder, onConfirm }: { file: ProjectFile; /** Named where a project has several files. */ folder: boolean; onConfirm: (c: Confirmation) => void }) {
  const [info, setInfo] = useState(false);
  const where = fileWhere(file);
  const waits = !!file.error || canTrust(file);
  const facts = [folder && where, !file.error && `${file.agents.length} ${file.agents.length === 1 ? "agent" : "agents"}`].filter(Boolean).join(" · ");
  return (
    <section className="project-file" aria-label={`vendetta.toml in ${where}`}>
      <button type="button" className="item project-file__about" aria-haspopup="dialog" title={file.folder} onClick={() => setInfo(true)}>
        <span className="project-file__name">vendetta.toml</span>
        <span className="project-file__facts">
          {facts}
          {!waits && (
            <>
              {" · "}
              <span className="project-file__state">{fileState(file).toLowerCase()}</span>
            </>
          )}
        </span>
        {waits && <span className={cx("project-file__state", "project-file__need", file.error && "is-alarm")}>{file.error ? fileState(file) : "Trust…"}</span>}
        {!waits && file.pending.length > 0 && <span className="project-file__need">{file.pending.length} to approve</span>}
        <ChevronRight size={14} className="muted" aria-hidden />
      </button>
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

/** Everything the app knows of one project file: what waits for the owner first, then its state and what it declares. */
export function ProjectFileInfo({ file, onClose, onConfirm }: { file: ProjectFile; onClose: () => void; onConfirm: (c: Confirmation) => void }) {
  const busy = useApp((s) => s.fileBusy.has(fileKey(file)));
  const note = fileNote(file) ?? STATE_MEANING[file.state];
  const footer = canTrust(file) ? (
    <>
      <Button onClick={onClose}>Cancel</Button>
      <Button variant="primary" busy={busy} onClick={() => onConfirm(trustConfirmation(file))}>
        Trust
      </Button>
    </>
  ) : (
    file.trusted && (
      <Button busy={busy} onClick={() => onConfirm(untrustConfirmation(file))}>
        Untrust
      </Button>
    )
  );
  return (
    <Dialog title={`vendetta.toml in ${fileWhere(file)}`} onClose={onClose} wide className="file-info" footer={footer || undefined}>
      {note && <p className="file-info__note">{note}</p>}
      {file.error && (
        <section aria-label="Error">
          <SectionLabel as="h3" title="Error" />
          <pre className="file-info__error mono">{file.error}</pre>
        </section>
      )}
      {file.pending.length > 0 && (
        <section aria-label="Awaiting approval">
          <SectionLabel as="h3" title={<>Awaiting approval <span className="num">{file.pending.length}</span></>} />
          <ul className="rows">
            {file.pending.map((item) => (
              <li key={`${item.kind}:${item.id}`} className="item">
                <span className="item__body item__sub is-prose">{pendingLine(item, file.agents)}</span>
                {file.state === "trusted" && (
                  <span className="item__control">
                    <ApproveButton file={file} item={item} onConfirm={onConfirm} />
                  </span>
                )}
              </li>
            ))}
          </ul>
        </section>
      )}
      <RuledTable className="file-info__facts">
        <RuledRow label="Project">{file.project}</RuledRow>
        <RuledRow label="Folder" mono>
          {file.folder}
        </RuledRow>
        {file.worker && <RuledRow label="Worker">{file.worker}</RuledRow>}
        <RuledRow label="State">
          <span className={cx(file.error && "is-alarm")}>{fileStateLine(file)}</span>
        </RuledRow>
        {!!file.workflows?.length && <RuledRow label="Workflows">{file.workflows.join(", ")}</RuledRow>}
      </RuledTable>
      <section aria-label="Agents">
        <SectionLabel as="h3" title={<>Agents <span className="num">{file.agents.length}</span></>} />
        {file.agents.length ? (
          <ul className="rows">
            {file.agents.map((agent, at) => {
              const why = reasonText(agent.reason);
              return (
                <li key={agent.id} className="item" data-declared={agent.id}>
                  <span className="item__body">
                    <span className="item__line">
                      <span className="item__title">{agent.name ?? agent.id}</span>
                      {agent.name && agent.name !== agent.id && <DeclaredId id={agent.id} />}
                      <span className={cx("file-info__state", agent.state === "failed" && "is-alarm")}>
                        {DECLARED_LABEL[agent.state]}
                        {why ? `: ${why}` : ""}
                      </span>
                    </span>
                    <span className="item__sub is-prose">{fileView(file)?.agents[at]?.run ?? agentSetup(agent)}</span>
                  </span>
                </li>
              );
            })}
          </ul>
        ) : (
          <p className="muted small">It declares no agents.</p>
        )}
      </section>
      <section aria-label="Schedules">
        <SectionLabel as="h3" title={<>Schedules <span className="num">{file.schedules.length}</span></>} />
        {file.schedules.length ? (
          <ul className="rows">
            {file.schedules.map((schedule) => (
              <li key={schedule.id} className="item" data-schedule={schedule.id}>
                <span className="item__body">
                  <span className="item__title">{schedule.id}</span>
                  <span className="item__sub is-prose">{scheduleWhen(schedule)}</span>
                  <span className="item__sub is-prose">{scheduleTarget(schedule)}</span>
                  {schedule.cwd && <span className="item__sub is-prose mono">{schedule.cwd}</span>}
                </span>
              </li>
            ))}
          </ul>
        ) : (
          <p className="muted small">It declares no schedules.</p>
        )}
      </section>
      <p className="file-info__about muted small">
        Trusting the project runs what its file declares and keeps it in step with later edits; anything added afterwards waits for your approval. The file is edited in the repository, not here.
      </p>
    </Dialog>
  );
}

/** What a state means where the file's own note says nothing. */
const STATE_MEANING: Partial<Record<ProjectFile["state"], string>> = {
  trusted: "Its agents run and its schedules are in the scheduler, kept in step with the file.",
};

function ApproveButton({ file, item, onConfirm }: { file: ProjectFile; item: PendingItem; onConfirm: (c: Confirmation) => void }) {
  const busy = useApp((s) => s.fileBusy.has(`${fileKey(file)} ${item.kind}:${item.id}`));
  return (
    <Button size="sm" icon={<Check size={14} />} busy={busy} onClick={() => onConfirm(approveConfirmation(file, item))}>
      Approve
    </Button>
  );
}

/** A declared agent's state on a row while it has no chat: what the file's state reads as. */
const declaredState = (agent: DeclaredAgent): AgentState => (agent.state === "starting" || agent.state === "waiting" ? "starting" : agent.state === "running" ? "unknown" : "exited");

/** What the file calls an agent, beside its name. */
const DeclaredId = ({ id }: { id: string }) => (
  <span className="declared-id mono" title={`Its id in the file: ${id}`}>
    {id}
  </span>
);

/** What the project's page says already. */
const SAID_ABOVE = ["project", "manager"] as const;

export function DeclaredRow({ file, agent, depth, team, folded = false, foldable = true, onConfirm }: { file: ProjectFile; agent: DeclaredAgent; depth: number; onConfirm: (c: Confirmation) => void } & TeamProps) {
  const topic = useApp((s) => Object.values(s.state.topics).find((t) => t.declared?.id === agent.id && fileKey(t.declared) === fileKey(file)));
  const place = usePlace(topic, SAID_ABOVE);
  const busy = useApp((s) => s.fileBusy.has(`${fileKey(file)} agent:${agent.id}`));
  const name = agent.name ?? agent.id;
  const why = reasonText(agent.reason);
  const approve = file.state === "trusted" && awaitsApproval(file, agent);
  const pending = file.pending.find((p) => p.kind === "agent" && p.id === agent.id) ?? { kind: "agent", id: agent.id, agent };
  const shown = useShown(topic);
  const state = topic ? shown.state : declaredState(agent);
  const body = (
    <>
      <span className="row__glyph">{agent.state === "failed" ? <TriangleAlert size={16} className="tone-alarm-text" aria-label="Failed" /> : <StateGlyph state={state} team={shown.team} size={16} />}</span>
      <span className="row__body">
        <span className="row__top">
          <ChatPicture avatar={topic?.avatar} />
          <span className="row__title">{name}</span>
          {name !== agent.id && <DeclaredId id={agent.id} />}
          {topic?.muted && <MutedMark />}
          <DeclaredMark />
        </span>
        {why && <span className={cx("row__says", agent.state === "failed" && "is-alarm")}>{why}</span>}
        <span className="row__bottom">
          <PlaceLine parts={place} provider={topic?.provider} className="row__place" />
          <span className="row__facts">
            <span className={cx("row__declared", agent.state === "failed" && "is-alarm")}>{DECLARED_LABEL[agent.state]}</span>
          </span>
        </span>
      </span>
    </>
  );
  return (
    <div className={cx("row", "declared-row", depth > 0 && "row--member", topic?.muted && "is-muted")} style={depth > 0 ? ({ "--depth": depth } as React.CSSProperties) : undefined} data-depth={depth || undefined} data-declared={agent.id}>
      {topic ? (
        <a className="row__link declared-row__open" href={`#/topic/${encodeURIComponent(topic.id)}`} title="Open its chat">
          {body}
        </a>
      ) : (
        <span className="row__link declared-row__open">{body}</span>
      )}
      {team !== undefined && <TeamFoldButton topic={placeholderId(file, agent)} count={team} folded={folded} foldable={foldable} />}
      {approve && (
        <Button size="sm" icon={<Check size={14} />} busy={busy} onClick={() => onConfirm(approveConfirmation(file, pending))}>
          Approve
        </Button>
      )}
      {!approve && canStart(agent) && (
        <Button size="sm" icon={<Play size={14} />} busy={busy} onClick={() => void store.startDeclared(file, agent.id, name)}>
          Start
        </Button>
      )}
    </div>
  );
}
