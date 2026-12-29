// Moving a chat to another of the owner's linked computers: computer picker,
// idle stop confirmation, 20 s copy_lacks retry, Move anyway, and project picker.
import { useEffect, useMemo, useRef, useState } from "react";
import { COPY_LACKS_POLL_MS, type MoveTarget, currentComputer, decideMoveRefusal, moveStopSentence, moveTargets } from "../kit/chatMove";
import type { Topic } from "../kit/models";
import { workerIcon } from "../kit/workers";
import { store, useApp } from "../model/store";
import { Button, Dialog, Spinner, WorkerGlyph } from "./common";

const UNCERTAIN_HINT = "It may have happened; check the chat before trying again.";
const IN_TURN = new Set(["running", "question", "approval", "starting"]);

type Step =
  | { kind: "pick" }
  | { kind: "confirmStop"; target: MoveTarget }
  | { kind: "working"; target: MoveTarget; label: string }
  | { kind: "confirmCopy"; target: MoveTarget; knowing: "copy_lacks" | "copy_unclear"; message: string; project?: string }
  | { kind: "pickProject"; target: MoveTarget; message: string; knowing?: "copy_lacks" | "copy_unclear" }
  | { kind: "failed"; message: string };

export function MoveDialog({ topic, info, onClose }: { topic: string; info: Topic; onClose: () => void }) {
  const workers = useApp((s) => s.workerList);
  const pairedWorker = useApp((s) => s.pairedWorker);
  const projects = useApp((s) => s.projects);
  const projectsLoading = useApp((s) => s.projectsLoading);
  const targets = useMemo(() => moveTargets(workers, info.worker?.id, pairedWorker), [workers, info.worker?.id, pairedWorker]);
  const from = useMemo(() => currentComputer(workers, info.worker?.id, info.worker?.name, pairedWorker), [workers, info.worker?.id, info.worker?.name, pairedWorker]);
  const [step, setStep] = useState<Step>({ kind: "pick" });
  const alive = useRef(true);
  const busy = useRef(false);
  useEffect(() => {
    return () => {
      alive.current = false;
    };
  }, []);

  const attempt = async (
    target: MoveTarget,
    opts: { knowing?: "copy_lacks" | "copy_unclear"; project?: string; stoppedJustNow?: boolean; startedAt?: number; retrying?: boolean } = {},
  ) => {
    if (!opts.retrying) {
      if (busy.current) return;
      busy.current = true;
    }
    const startedAt = opts.startedAt ?? Date.now();
    setStep({ kind: "working", target, label: `Moving to ${target.name}…` });
    const outcome = await store.moveAgent(topic, { to: target.name, knowing: opts.knowing, project: opts.project, from });
    if (!alive.current) return;
    if (outcome.kind === "done") {
      busy.current = false;
      onClose();
      return;
    }
    if (outcome.kind === "uncertain") {
      busy.current = false;
      setStep({ kind: "failed", message: `${outcome.message} ${UNCERTAIN_HINT}` });
      void store.moveAgent(topic, { from });
      return;
    }
    const elapsed = Date.now() - startedAt;
    const reason = outcome.kind === "failed" ? outcome.reason : undefined;
    const decision = decideMoveRefusal(reason, outcome.message, !!opts.stoppedJustNow, elapsed);
    if (decision.kind === "confirmStop") {
      busy.current = false;
      setStep({ kind: "confirmStop", target });
    } else if (decision.kind === "retry") {
      await new Promise((resolve) => setTimeout(resolve, COPY_LACKS_POLL_MS));
      if (!alive.current) return;
      await attempt(target, { ...opts, startedAt, retrying: true });
    } else if (decision.kind === "confirmCopy") {
      busy.current = false;
      setStep({ kind: "confirmCopy", target, knowing: decision.knowing, message: decision.message, project: opts.project });
    } else if (decision.kind === "pickProject") {
      busy.current = false;
      if (!projects) void store.refreshProjects();
      setStep({ kind: "pickProject", target, message: decision.message, knowing: opts.knowing });
    } else {
      busy.current = false;
      setStep({ kind: "failed", message: decision.message });
    }
  };

  const choose = (target: MoveTarget) => {
    if (busy.current) return;
    void attempt(target);
  };

  const stopAndMove = async (target: MoveTarget) => {
    if (busy.current) return;
    const live = store.state.topics[topic]?.state;
    if (live && IN_TURN.has(live)) {
      setStep({ kind: "failed", message: "Move once the turn has ended" });
      return;
    }
    busy.current = true;
    setStep({ kind: "working", target, label: "Stopping agent…" });
    const stopped = await store.stopAgent(topic);
    if (!alive.current) return;
    if (stopped.kind !== "done") {
      busy.current = false;
      const message = stopped.kind === "uncertain" ? `${stopped.message} ${UNCERTAIN_HINT}` : stopped.message;
      setStep({ kind: "failed", message });
      if (stopped.kind === "uncertain") void store.moveAgent(topic, { from });
      return;
    }
    await attempt(target, { stoppedJustNow: true, startedAt: Date.now(), retrying: true });
  };

  const ownerProjects = useMemo(() => (projects ?? []).filter((p) => !!p.id), [projects]);

  return (
    <Dialog
      title="Move to another computer"
      className="dialog--picker"
      onClose={onClose}
      footer={
        step.kind === "confirmStop" ? (
          <>
            <Button onClick={onClose}>Cancel</Button>
            <Button variant="primary" onClick={() => void stopAndMove(step.target)}>
              Yes
            </Button>
          </>
        ) : step.kind === "confirmCopy" ? (
          <>
            <Button onClick={onClose}>Cancel</Button>
            <Button variant="primary" onClick={() => void attempt(step.target, { knowing: step.knowing, project: step.project })}>
              Move anyway
            </Button>
          </>
        ) : step.kind === "failed" ? (
          <Button onClick={onClose}>Close</Button>
        ) : (
          <Button onClick={onClose}>Cancel</Button>
        )
      }
    >
      {step.kind === "pick" && (
        <div className="picker-list" role="listbox" aria-label="Computers">
          {targets.map((target) => (
            <button key={target.id} type="button" className="item" onClick={() => choose(target)}>
              <WorkerGlyph icon={workerIcon(target)} size={15} />
              <span>{target.name}</span>
            </button>
          ))}
        </div>
      )}
      {step.kind === "confirmStop" && <p className="confirm-message">{moveStopSentence(step.target.name)}</p>}
      {step.kind === "working" && (
        <div className="empty-inline">
          <Spinner />
          <span>{step.label}</span>
        </div>
      )}
      {step.kind === "confirmCopy" && <p className="confirm-message">{step.message}</p>}
      {step.kind === "pickProject" && (
        <>
          <p className="confirm-message">{step.message}</p>
          {projectsLoading && !ownerProjects.length ? (
            <div className="empty-inline">
              <Spinner />
              <span>Loading projects…</span>
            </div>
          ) : (
            <div className="picker-list" role="listbox" aria-label="Projects">
              {ownerProjects.map((project) => (
                <button
                  key={project.id}
                  type="button"
                  className="item"
                  onClick={() => void attempt(step.target, { knowing: step.knowing, project: project.id })}
                >
                  <span>{project.name}</span>
                </button>
              ))}
            </div>
          )}
        </>
      )}
      {step.kind === "failed" && <p className="confirm-message">{step.message}</p>}
    </Dialog>
  );
}
