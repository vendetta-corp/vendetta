// Moving a chat to another of the owner's linked computers: computer picker,
// confirmation of what stays behind (with "Move now" mid-turn), Move anyway, and project picker.
import { useEffect, useMemo, useRef, useState } from "react";
import { type MoveTarget, currentComputer, decideMoveRefusal, moveConfirmSentence, moveTargets } from "../kit/chatMove";
import type { Topic } from "../kit/models";
import { workerIcon } from "../kit/workers";
import { store, useApp } from "../model/store";
import { Button, Dialog, Spinner, WorkerGlyph } from "./common";

const UNCERTAIN_HINT = "It may have happened; check the chat before trying again.";
const IN_TURN = new Set(["running", "question", "approval", "starting"]);

type Step =
  | { kind: "pick" }
  | { kind: "confirm"; target: MoveTarget }
  | { kind: "working"; target: MoveTarget; label: string }
  | { kind: "confirmCopy"; target: MoveTarget; knowing: "copy_lacks" | "copy_unclear"; message: string; project?: string; stop?: "now" }
  | { kind: "pickProject"; target: MoveTarget; message: string; knowing?: "copy_lacks" | "copy_unclear"; stop?: "now" }
  | { kind: "failed"; message: string };

export function MoveDialog({ topic, info, onClose }: { topic: string; info: Topic; onClose: () => void }) {
  const workers = useApp((s) => s.workerList);
  const pairedWorker = useApp((s) => s.pairedWorker);
  const projects = useApp((s) => s.projects);
  const projectsLoading = useApp((s) => s.projectsLoading);
  const targets = useMemo(() => moveTargets(workers, info.worker?.id, pairedWorker), [workers, info.worker?.id, pairedWorker]);
  const from = useMemo(() => currentComputer(workers, info.worker?.id, info.worker?.name, pairedWorker), [workers, info.worker?.id, info.worker?.name, pairedWorker]);
  const inTurn = IN_TURN.has(info.state);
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
    opts: { knowing?: "copy_lacks" | "copy_unclear"; project?: string; stop?: "now" } = {},
  ) => {
    if (busy.current) return;
    busy.current = true;
    setStep({ kind: "working", target, label: `Moving to ${target.name}…` });
    const outcome = await store.moveAgent(topic, {
      to: target.name,
      knowing: opts.knowing,
      project: opts.project,
      stop: opts.stop,
      from,
    });
    if (!alive.current) return;
    busy.current = false;
    if (outcome.kind === "done") {
      onClose();
      return;
    }
    if (outcome.kind === "uncertain") {
      setStep({ kind: "failed", message: `${outcome.message} ${UNCERTAIN_HINT}` });
      void store.moveAgent(topic, { from });
      return;
    }
    const reason = outcome.kind === "failed" ? outcome.reason : undefined;
    const decision = decideMoveRefusal(reason, outcome.message);
    if (decision.kind === "confirmCopy") {
      setStep({ kind: "confirmCopy", target, knowing: decision.knowing, message: decision.message, project: opts.project, stop: opts.stop });
    } else if (decision.kind === "pickProject") {
      if (!projects) void store.refreshProjects();
      setStep({ kind: "pickProject", target, message: decision.message, knowing: opts.knowing, stop: opts.stop });
    } else {
      setStep({ kind: "failed", message: decision.message });
    }
  };

  const choose = (target: MoveTarget) => {
    if (busy.current) return;
    setStep({ kind: "confirm", target });
  };

  const ownerProjects = useMemo(() => (projects ?? []).filter((p) => !!p.id), [projects]);

  return (
    <Dialog
      title="Move to another computer"
      className="dialog--picker"
      onClose={onClose}
      footer={
        step.kind === "confirm" ? (
          <>
            <Button onClick={onClose}>Cancel</Button>
            {inTurn && (
              <Button onClick={() => void attempt(step.target, { stop: "now" })}>
                Move now
              </Button>
            )}
            <Button variant="primary" onClick={() => void attempt(step.target)}>
              {inTurn ? "Move when done" : "Move"}
            </Button>
          </>
        ) : step.kind === "confirmCopy" ? (
          <>
            <Button onClick={onClose}>Cancel</Button>
            <Button variant="primary" onClick={() => void attempt(step.target, { knowing: step.knowing, project: step.project, stop: step.stop })}>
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
      {step.kind === "confirm" && <p className="confirm-message">{moveConfirmSentence(step.target.name, inTurn)}</p>}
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
                  onClick={() => void attempt(step.target, { knowing: step.knowing, project: project.id, stop: step.stop })}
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
