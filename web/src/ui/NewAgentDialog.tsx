// The new agent and new manager dialog: project and its place, provider, model and effort, and a manager's team.
import { ChevronDown, Search, X } from "lucide-react";
import { useEffect, useId, useMemo, useRef, useState } from "react";
import * as chat from "../kit/chatState";
import { type LaunchProject, launchKey, launchProjects, launchTitle, rankProjects, sharedProjects } from "../kit/launch";
import { NEW_AGENT_WORDS } from "../kit/newAgent";
import { CHATS } from "../kit/constants";
import { groupTitle } from "../kit/sharing";
import { store, useApp } from "../model/store";
import { Button, Dialog, Empty, Segmented, Spinner, cx } from "./common";
import { finePointer } from "./viewport";
import { ChoicePicker, PickField, ReadingChoices } from "./TeamChoices";
import { AgentPick, HeadlessPick, HostPick, LoginMenu, ProjectOption, ProviderMenu, RunName } from "./picks";
import { PlacePicker } from "./Places";
import { offersPlaces } from "../kit/places";
import { useChosenProject, useNewAgent, useProjectRows } from "./newAgentForm";

type AgentKind = "agent" | "manager";

/** The projects a manager's list shows before "Show all". */
const MANAGER_PROJECTS = 5;

/** Live agents in each project, wherever the list shows them. */
function liveIn(state: chat.ChatState): Map<string, number> {
  const map = new Map<string, number>();
  for (const topic of Object.values(state.topics)) {
    if (topic.master || topic.state === "exited") continue;
    const group = topic.group ? state.groups[topic.group] : undefined;
    const name = group ? groupTitle(group) : "Other";
    map.set(name, (map.get(name) ?? 0) + 1);
  }
  return map;
}

/**
 * Starts an agent in any project, including ones without agents right now, or a
 * manager: with a team of chosen chats, and the owner's request for it. An agent
 * starts when its project is picked; a manager once the owner says so, so its
 * request can be written first. Either may run on a model and effort of its
 * provider's, or the provider's own defaults. Opened from a project, it offers
 * that one alone with Start, until the owner asks for another. A project with
 * more than one place is chosen first, as a manager's is, so where it starts can be.
 */
export function NewAgentDialog({ project, members: chosen, manager = false, onClose }: { project?: string; members?: string[]; manager?: boolean; onClose: () => void }) {
  const listed = useApp((s) => s.projects);
  const groups = useApp((s) => s.state.groups);
  const shared = useMemo(() => sharedProjects(groups), [groups]);
  const projects = useMemo(() => (listed || shared.length ? launchProjects(listed ?? [], shared) : undefined), [listed, shared]);
  const projectsError = useApp((s) => s.projectsError);
  const projectsLoading = useApp((s) => s.projectsLoading);
  const online = useApp((s) => s.link.kind === "online");
  const live = useApp((s) => s.state);
  const [members, setMembers] = useState<string[]>(() => chosen ?? []);
  const [kind, setKind] = useState<AgentKind>(manager || members.length ? "manager" : "agent");
  // A team's manager starts where its first agent runs, unless a project was named.
  const [query, setQuery] = useState("");
  /** Opened from a project, the dialog offers it alone until asked for others. */
  const [others, setOthers] = useState(project === undefined);
  /** A manager's projects show past the first few once asked. */
  const [all, setAll] = useState(false);
  /** The project it opens on, by its name. */
  const [opened] = useState<string | undefined>(() => {
    const first = chosen?.map((id) => live.topics[id]).find(Boolean);
    // A manager starts in Chats unless the owner picks another.
    return project ?? ((first?.group && live.groups[first.group] && groupTitle(live.groups[first.group])) || (manager || first ? CHATS : undefined));
  });
  /** The one picked in the list since. */
  const [picked, setPicked] = useState<LaunchProject>();
  const chosenProject = useChosenProject(projects, picked, projects?.find((p) => launchTitle(p) === opened), true);
  const chosenKey = chosenProject && launchKey(chosenProject);
  const [request, setRequest] = useState("");
  const [pickingPlace, setPickingPlace] = useState(false);
  const [starting, setStarting] = useState<string | null>(null);
  /** The project Enter picks, moved with the arrow keys. */
  const [active, setActive] = useState(0);
  const listId = useId();
  const projectField = useRef<HTMLInputElement>(null);
  useEffect(() => {
    store.refreshProjects();
    // After the dialog opens, which focuses its first control. On a touch screen the
    // keyboard would cover the choices, so the field waits for a tap, as on iOS.
    if (finePointer()) projectField.current?.focus();
  }, []);
  // Asked on every opening, as on iOS: a new model may have come since.
  useEffect(() => {
    if (online) void store.refreshLaunchOptions();
  }, [online]);
  const counts = useMemo(() => liveIn(live), [live]);
  const searching = query.trim() !== "";
  const from = projects?.find((p) => launchTitle(p) === project);
  // Best matches first while searching, else with the named project on top: alone, unless the owner looks further.
  const found = useMemo(() => {
    const ranked = rankProjects(projects ?? [], query);
    const named = project === undefined || searching ? -1 : ranked.findIndex((p) => p === from);
    if (named < 0) return ranked;
    return others ? [ranked[named], ...ranked.filter((_, i) => i !== named)] : [ranked[named]];
  }, [projects, query, project, searching, others, from]);
  // A manager's request and team follow, so its list starts short.
  const short = kind === "manager" && !searching && !all && found.length > MANAGER_PROJECTS + 1;
  const shown = useMemo(() => {
    if (!short) return found;
    const first = found.slice(0, MANAGER_PROJECTS);
    const at = found.find((p) => launchKey(p) === chosenKey);
    return at && !first.includes(at) ? [...first, at] : first;
  }, [short, found, chosenKey]);
  const highlighted = Math.min(active, shown.length - 1);
  useEffect(() => {
    document.getElementById(`${listId}-${highlighted}`)?.scrollIntoView({ block: "nearest" });
  }, [listId, highlighted]);
  const managing = kind === "manager";
  // A project is chosen for a manager, for an agent whose project was named, and once one that asks where is.
  const picking = managing || project !== undefined || (!!chosenProject && offersPlaces(chosenProject));
  const { form, provider, choices, choice, team, lostPlace, runs, pickPlace, runName, nameRun, pickProvider, pickHeadless, pickLogin, setChoice, setTeam, formFor } = useNewAgent({ project: chosenProject, manager: managing });
  const rowOf = useProjectRows(projects, provider, form.provider, managing);
  /** Whether a press on a project's row picks it; else it starts an agent there. */
  const picks = (p: LaunchProject) => managing || offersPlaces(p);
  const refusal = (p: LaunchProject) => (picks(p) ? rowOf(p).no_pick : rowOf(p).no_start);
  /** The note says why nothing starts there. */
  const blocked = !!form.refused && form.refused === form.note;
  const lone = !others && !searching && found.length === 1 && found[0] === from;
  const projectLabel = lone || searching || picking ? "Project" : "Project: pick one to start";
  /** Enter in a typed model's field moves on to the project. */
  const toProject = () => projectField.current?.focus();
  const start = async (p: LaunchProject) => {
    // Its own place, login and harness, whichever project was chosen before.
    const { refused, create } = formFor(p);
    if (refused || starting !== null) return;
    setStarting(launchKey(p));
    const outcome = await store.createAgent(managing ? { ...create, manager: true, members, task: request } : create);
    setStarting(null);
    if (outcome.kind === "failed") return;
    // Whatever was chosen for its team is in it now, or the owner checks the list.
    if (managing && chosen) store.endSelecting();
    if (outcome.kind === "done") onClose();
  };
  // A tap starts an agent at once only where there is no place to choose.
  const pick = (p: LaunchProject) => (picks(p) ? setPicked(p) : void start(p));
  const findKeys = (e: React.KeyboardEvent<HTMLInputElement>) => {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      const step = e.key === "ArrowDown" ? 1 : -1;
      setActive(Math.max(0, Math.min(shown.length - 1, highlighted + step)));
    } else if (e.key === "Enter" && !e.nativeEvent.isComposing) {
      e.preventDefault();
      const p = shown[highlighted];
      if (p && starting === null && !refusal(p)) pick(p);
    }
  };
  return (
    <>
      <Dialog
        title={managing ? "New manager" : "New agent"}
        className="dialog--create"
        onClose={onClose}
        footer={
          // A manager always waits for Start; an agent does when its project was named.
          picking && (
            <>
              {managing && starting !== null && <span className="muted small dialog__note">It reads its brief before Vendetta answers.</span>}
              <Button onClick={onClose}>{starting !== null ? "Close" : "Cancel"}</Button>
              <Button
                variant="primary"
                busy={starting !== null}
                disabled={!chosenProject || !!form.refused || starting !== null}
                label={chosenProject && `Start the ${managing ? "manager" : "agent"} in ${chosenProject.name}`}
                onClick={() => chosenProject && start(chosenProject)}
              >
                Start
              </Button>
            </>
          )
        }
      >
        {!members.length && (
          <Segmented
            label="Type"
            value={kind}
            onChange={setKind}
            options={[
              { value: "agent", label: "Agent" },
              { value: "manager", label: "Manager", title: "An agent that runs a team of agents in a project" },
            ]}
          />
        )}
        <label className="field">
          <span className="field__label">{projectLabel}</span>
          <span className="search">
            <Search size={15} aria-hidden />
            <input
              value={query}
              onChange={(e) => {
                setQuery(e.target.value);
                setActive(0);
              }}
              ref={projectField}
              onKeyDown={findKeys}
              placeholder={lone ? "Find another project" : "Find a project by name or folder"}
              aria-label="Find a project"
              role="combobox"
              aria-expanded
              aria-controls={listId}
              aria-autocomplete="list"
              aria-activedescendant={shown.length ? `${listId}-${highlighted}` : undefined}
            />
          </span>
        </label>
        <div className={cx("project-picker", (lone || short) && "is-whole")} id={listId} role="listbox" aria-label="Projects">
          {!projects &&
            (projectsError && !projectsLoading ? (
              <Empty title="Projects unavailable" action={<Button onClick={() => store.refreshProjects()}>Try again</Button>}>
                {projectsError}
              </Empty>
            ) : (
              <div className="center">
                <Spinner label="Loading projects" />
              </div>
            ))}
          {projects && !shown.length && searching && <p className="project-picker__none">No project matches “{query.trim()}”.</p>}
          {projects && !projects.length && !searching && (
            <Empty title="No projects yet">An agent starts in a project.</Empty>
          )}
          {shown.map((p, i) => {
            return (
              <ProjectOption
                key={launchKey(p)}
                id={`${listId}-${i}`}
                project={p}
                row={rowOf(p)}
                refused={refusal(p)}
                query={query}
                live={counts.get(launchTitle(p))}
                active={i === highlighted}
                chosen={picking && chosenKey === launchKey(p)}
                selected={picks(p) ? chosenKey === launchKey(p) : i === highlighted}
                disabled={starting !== null}
                onPoint={() => i !== highlighted && setActive(i)}
                onPick={() => pick(p)}
              >
                {!managing && starting === launchKey(p) ? (
                  <Spinner label={`Starting an agent in ${p.name}`} />
                ) : !managing && p === from && !offersPlaces(p) ? (
                  <span className="project-option__start">Start</span>
                ) : undefined}
              </ProjectOption>
            );
          })}
        </div>
        {projects && lone && (
          <button type="button" className="project-picker__more" disabled={starting !== null} onClick={() => setOthers(true)}>
            <ChevronDown size={15} aria-hidden /> Another project…
          </button>
        )}
        {short && (
          <button type="button" className="project-picker__more" onClick={() => setAll(true)}>
            <ChevronDown size={15} aria-hidden /> Show all {found.length} projects
          </button>
        )}
        <div className="picks">
          {chosenProject && picking && (
            <div className="field is-wide">
              <span className="field__label" aria-hidden>
                Host
              </span>
              <HostPick field project={chosenProject} form={form} runs={runs} onOpen={() => setPickingPlace(true)} />
              <RunName form={form} value={runName} disabled={starting !== null} onChange={nameRun} onEnter={toProject} />
              {form.note && (
                <p className={cx("field__help", blocked && "is-error")} role={blocked ? "alert" : undefined}>
                  {form.note}
                </p>
              )}
              {form.notes.length > 0 && (
                <div className="placement field__help" data-testid="new-agent-placement">
                  {form.notes.map((note) => (
                    <p key={note}>{note}</p>
                  ))}
                </div>
              )}
            </div>
          )}
          <PickField label="Harness" wide={form.logins.length < 2}>
            <ProviderMenu field form={form} onChange={pickProvider} />
          </PickField>
          {form.logins.length > 1 && (
            <PickField label="Login">
              <LoginMenu field logins={form.logins} onPick={pickLogin} />
            </PickField>
          )}
        </div>
        {!form.settled && (
          <div className="picks">
            <ReadingChoices />
          </div>
        )}
        {choices && form.settled && (
          <div className="picks">
            <ChoicePicker key={choices.provider} provider={choices} efforts={form.efforts} start={form.default} choice={choice} onChange={setChoice} onModelEnter={toProject} />
          </div>
        )}
        {form.headless && (
          <div className="picks">
            <div className="is-wide">
              <HeadlessPick form={form} disabled={starting !== null} onChange={pickHeadless} />
            </div>
          </div>
        )}
        {managing && (
          <>
            <label className="field">
              <span className="field__label">Request</span>
              <textarea
                value={request}
                onChange={(e) => setRequest(e.target.value)}
                rows={2}
                placeholder="What should the team get done? Optional."
                disabled={starting !== null}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && (e.metaKey || e.ctrlKey) && chosenProject && starting === null) {
                    e.preventDefault();
                    void start(chosenProject);
                  }
                }}
              />
            </label>
            <div className="field">
              <span className="field__label">Team</span>
              {members.length ? (
                <ul className="rows" aria-label="Team">
                  {members.map((id) => {
                    const topic = live.topics[id];
                    const name = chat.displayName(live, id);
                    return (
                      <li key={id} className="item">
                        {topic ? <AgentPick topic={topic} title={name} /> : <span className="item__body item__title">{name}</span>}
                        <span className="item__control">
                          <Button variant="ghost" size="sm" label={`Remove ${name}`} icon={<X size={14} />} disabled={starting !== null} onClick={() => setMembers(members.filter((m) => m !== id))} />
                        </span>
                      </li>
                    );
                  })}
                </ul>
              ) : (
                <p className="field__help">{NEW_AGENT_WORDS.team_empty}</p>
              )}
            </div>
          </>
        )}
        {managing && choices && (
          <div className="picks">
            <ChoicePicker
              key={`team-${choices.provider}`}
              team
              provider={choices}
              efforts={form.team_efforts}
              start={form.team_default}
              choice={team}
              onChange={setTeam}
              onModelEnter={toProject}
              names={{ model: "Team model", effort: "Team effort" }}
            />
          </div>
        )}
      </Dialog>
      {pickingPlace && chosenProject && form.place && <PlacePicker project={chosenProject} lost={lostPlace} chosen={form.place.place} onPick={pickPlace} onClose={() => setPickingPlace(false)} />}
    </>
  );
}
