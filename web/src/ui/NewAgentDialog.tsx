// The new agent and new manager dialog: project and its place, provider, model and effort, and a manager's team.
import { Check, ChevronDown, Folder, Plus, Search, X } from "lucide-react";
import { useEffect, useId, useMemo, useRef, useState } from "react";
import * as chat from "../kit/chatState";
import { type Choice, type LaunchProject, choiceArgs, launchableProviders, machineOnlyWords, machineProvider, machineProviders, keepChoice, launchKey, launchNote, launchPlace, launchProjects, launchWhere, CHATS_NOTE, modelProblem, providerChoices, rankProjects, shortPath, teamArg } from "../kit/launch";
import { CHATS } from "../kit/constants";
import { readLocal, writeLocal } from "../model/storage";
import { store, useApp } from "../model/store";
import { Avatar, Button, Dialog, Empty, ProviderIcon, Segmented, TeamTags, Spinner, cx, providerName } from "./common";
import { finePointer } from "./viewport";
import { ChoicePicker, teamDefaults } from "./TeamChoices";
import { ContainerDialog } from "./Sharing";
import { highlight } from "./TopicRow";
import { PlaceLine, PlacePicker } from "./Places";
import { offersPlaces, placeOf, placeStarts } from "../kit/places";

type AgentKind = "agent" | "manager";

/** The projects a manager's list shows before "Show all". */
const MANAGER_PROJECTS = 5;

/** Live agents in each project, wherever the list shows them. */
function liveIn(state: chat.ChatState): Map<string, number> {
  const map = new Map<string, number>();
  for (const topic of Object.values(state.topics)) {
    if (topic.master || topic.state === "exited") continue;
    const name = (topic.group && state.groups[topic.group]?.name) || "Other";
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
  const containers = useApp((s) => s.containers[""]);
  const received = useApp((s) => s.state.shares?.received);
  const jobs = useApp((s) => s.state.jobs);
  const admin = useApp((s) => s.state.admin);
  const projects = useMemo(
    () => (listed || containers?.length || received?.some((r) => r.group) ? launchProjects(listed ?? [], containers ?? [], manager ? [] : (received ?? []), jobs) : undefined),
    [listed, containers, received, manager, jobs],
  );
  /** A project made here, then offered with the others. */
  const [making, setMaking] = useState(false);
  const projectsError = useApp((s) => s.projectsError);
  const projectsLoading = useApp((s) => s.projectsLoading);
  const options = useApp((s) => s.launchOptions);
  const harnesses = useApp((s) => s.harnesses);
  const online = useApp((s) => s.link.kind === "online");
  const live = useApp((s) => s.state);
  const [members, setMembers] = useState<string[]>(() => chosen ?? []);
  const [kind, setKind] = useState<AgentKind>(manager || members.length ? "manager" : "agent");
  // Simple mode: a project and a first message, no type, provider, model, or effort.
  const simple = useApp((s) => s.simple) && !manager && !members.length;
  /** What the new agent is asked first, sent once it takes input. */
  const [firstMessage, setFirstMessage] = useState("");
  // A team's manager starts where its first agent runs, unless a project was named.
  const [query, setQuery] = useState("");
  /** Opened from a project, the dialog offers it alone until asked for others. */
  const [others, setOthers] = useState(project === undefined);
  /** A manager's projects show past the first few once asked. */
  const [all, setAll] = useState(false);
  const [place, setPlace] = useState<string | undefined>(() => {
    const first = chosen?.map((id) => live.topics[id]).find(Boolean);
    // A manager starts in Chats unless the owner picks another.
    return project ?? ((first?.group && live.groups[first.group]?.name) || (manager || first ? CHATS : undefined));
  });
  const [request, setRequest] = useState("");
  /** Where the chosen project's agent starts; none is its default. */
  const [placePick, setPlacePick] = useState<string>();
  const [pickingPlace, setPickingPlace] = useState(false);
  const [provider, setProvider] = useState<string>(() => readLocal("newAgentProvider", ""));
  const [choice, setChoice] = useState<Choice>({ model: "", effort: "" });
  /** What a manager's own agents run on, for the provider chosen. */
  const [teamPick, setTeamPick] = useState<Choice>({ model: "", effort: "" });
  const [starting, setStarting] = useState<string | null>(null);
  /** The project Enter picks, moved with the arrow keys. */
  const [active, setActive] = useState(0);
  const listId = useId();
  const projectField = useRef<HTMLInputElement>(null);
  useEffect(() => {
    store.refreshProjects();
    void store.refreshContainers();
    // After the dialog opens, which focuses its first control. On a touch screen the
    // keyboard would cover the choices, so the field waits for a tap, as on iOS.
    if (finePointer()) projectField.current?.focus();
  }, []);
  useEffect(() => {
    if (online && !store.launchOptions) void store.refreshLaunchOptions();
  }, [online]);
  const counts = useMemo(() => liveIn(live), [live]);
  const searching = query.trim() !== "";
  // Best matches first while searching, else with the named project on top: alone, unless the owner looks further.
  const found = useMemo(() => {
    const ranked = rankProjects(projects ?? [], query);
    const named = project === undefined || searching ? -1 : ranked.findIndex((p) => p.name === project);
    if (named < 0) return ranked;
    return others ? [ranked[named], ...ranked.filter((_, i) => i !== named)] : [ranked[named]];
  }, [projects, query, project, searching, others]);
  // A manager's request and team follow, so its list starts short.
  const short = kind === "manager" && !searching && !all && found.length > MANAGER_PROJECTS + 1;
  const shown = useMemo(() => {
    if (!short) return found;
    const first = found.slice(0, MANAGER_PROJECTS);
    const picked = found.find((p) => p.name === place);
    return picked && !first.includes(picked) ? [...first, picked] : first;
  }, [short, found, place]);
  const highlighted = Math.min(active, shown.length - 1);
  useEffect(() => {
    document.getElementById(`${listId}-${highlighted}`)?.scrollIntoView({ block: "nearest" });
  }, [listId, highlighted]);
  const managing = kind === "manager";
  const chosenProject = projects?.find((p) => p.name === place);
  // A project is chosen for a manager, for an agent whose project was named, and once one that asks where is.
  const picking = managing || simple || project !== undefined || (!!chosenProject && offersPlaces(chosenProject));
  // Another project starts on its own default.
  useEffect(() => setPlacePick(undefined), [place]);
  // Where it starts: Chats, a shared project, and one with no record list no places.
  const startsOn = chosenProject && !chosenProject.chats && !chosenProject.group && chosenProject.places?.length ? placeOf(chosenProject, placePick) : undefined;
  const placeRefuses = !!startsOn && !placeStarts(startsOn);
  const simpleChosen = simple ? chosenProject : undefined;
  const lone = !others && !searching && found.length === 1 && found[0].name === project;
  const projectLabel = managing
    ? `Project · ${chosenProject?.name ?? "choose one"}`
    : lone || searching
      ? "Project"
      : picking && chosenProject
        ? `Project · ${chosenProject.name}, or pick another`
        : "Project · pick one to start";
  // Where it starts, for saying so; a container project's machine runs only the harnesses with `machines`.
  // A project another person shares is always a container project, at their machine.
  const machineOnly = (p: LaunchProject) => !!p.group || store.launchPlace(p.name) === "machine";
  const target: LaunchProject | undefined = chosenProject ?? (project !== undefined ? { name: project, cwd: "" } : undefined);
  const inMachine = !!target && machineOnly(target);
  const placeKind = inMachine ? "machine" : target ? store.launchPlace(target.name) : launchPlace(admin, false);
  /** A provider a project's agents can run: in a machine, one with `machines`, the default included. */
  const runs = (p: LaunchProject) => !machineOnly(p) || !provider || machineProviders(harnesses).includes(provider);
  /** What a launch in a machine names: the chosen harness when machines run it, else one they do. */
  const inMachineProvider = () => machineProvider(harnesses, provider, options?.default_provider);
  const choices = providerChoices(options, inMachine ? (inMachineProvider() ?? "") : provider);
  // The model fields say what is wrong with them.
  const problem = modelProblem(choice.model) ?? (managing ? modelProblem(teamPick.model) : undefined);
  const changeProvider = (value: string) => {
    const next = providerChoices(options, value);
    setChoice(keepChoice(choice, choices, next));
    setTeamPick(keepChoice(teamPick, choices, next));
    setProvider(value);
    writeLocal("newAgentProvider", value);
  };
  /** Enter in a typed model's field moves on to the project. */
  const toProject = () => projectField.current?.focus();
  const start = async (p: LaunchProject) => {
    if (problem) return;
    setStarting(launchKey(p));
    // A machine's agent is one machines run: the server's default may be another its image lacks.
    // Simple mode leaves the provider and its model and effort to the server, but in a machine.
    const where = launchWhere(p, p === chosenProject ? placePick : undefined);
    const launch = simple
      ? { ...where, provider: machineOnly(p) ? inMachineProvider() : undefined, prompt: firstMessage }
      : { ...where, provider: machineOnly(p) ? inMachineProvider() : provider || undefined, ...choiceArgs(choice) };
    const outcome = managing ? await store.createAgent({ ...launch, manager: true, members, task: request, team: teamArg(choices?.provider, teamPick) }) : await store.createAgent(launch);
    setStarting(null);
    if (outcome.kind === "failed") return;
    // Whatever was chosen for its team is in it now, or the owner checks the list.
    if (managing && chosen) store.endSelecting();
    if (outcome.kind === "done") onClose();
  };
  // A tap starts an agent at once only where there is no place to choose.
  const pick = (p: LaunchProject) => (managing || simple || offersPlaces(p) ? setPlace(p.name) : void start(p));
  const findKeys = (e: React.KeyboardEvent<HTMLInputElement>) => {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      const step = e.key === "ArrowDown" ? 1 : -1;
      setActive(Math.max(0, Math.min(shown.length - 1, highlighted + step)));
    } else if (e.key === "Enter" && !e.nativeEvent.isComposing) {
      e.preventDefault();
      const p = shown[highlighted];
      if (p && starting === null) pick(p);
    }
  };
  return (
    <Dialog
      title={managing ? "New manager" : "New agent"}
      className="dialog--create"
      onClose={onClose}
      footer={
        // A manager always waits for Start; an agent does when its project was named.
        picking && (
          <>
            {managing && starting !== null && <span className="muted small dialog__note">It reads its brief before Vendetta answers.</span>}
            {simple && starting !== null && firstMessage.trim() && <span className="muted small dialog__note">It gets your message once it is ready.</span>}
            <Button onClick={onClose}>{starting !== null ? "Close" : "Cancel"}</Button>
            <Button
              variant="primary"
              busy={starting !== null}
              disabled={!chosenProject || (!simple && !!problem) || starting !== null || placeRefuses}
              label={!managing && chosenProject ? `Start the agent in ${chosenProject.name}` : undefined}
              onClick={() => chosenProject && start(chosenProject)}
            >
              {managing ? "Start manager" : "Start"}
            </Button>
          </>
        )
      }
    >
      {!simple && (
      <div className="launch-choices">
        {!members.length && (
          <>
            <span className="launch-choices__label" aria-hidden>
              Type
            </span>
            <Segmented
              label="Type"
              value={kind}
              onChange={setKind}
              options={[
                { value: "agent", label: "Agent" },
                { value: "manager", label: "Manager", title: "An agent that runs a team of agents in a project" },
              ]}
            />
          </>
        )}
        <span className="launch-choices__label" aria-hidden>
          Provider
        </span>
        <Segmented
          label="Provider"
          value={inMachine ? (inMachineProvider() ?? "") : provider}
          onChange={changeProvider}
          options={(inMachine ? machineProviders(harnesses) : ["", ...launchableProviders(options, harnesses)]).map((p) => ({
            value: p,
            label: p ? (
              <>
                <ProviderIcon provider={p} decorative /> {providerName(p)}
              </>
            ) : (
              "Default"
            ),
            title: p ? undefined : options?.default_provider ? `The server’s default: ${providerName(options.default_provider)}` : "The server’s default",
          }))}
        />
        {choices && <ChoicePicker key={choices.provider} provider={choices} choice={choice} onChange={setChoice} onModelEnter={toProject} />}
        {managing && choices && (
          <ChoicePicker
            key={`team-${choices.provider}`}
            provider={choices}
            choice={teamPick}
            onChange={setTeamPick}
            onModelEnter={toProject}
            names={{ model: "Team model", effort: "Team effort" }}
            defaults={teamDefaults(choices)}
          />
        )}
        {managing && (
          <>
            <span className="launch-choices__label" aria-hidden>
              Team
            </span>
            {members.length ? (
              <ul className="team-list" aria-label="Team">
                {members.map((id) => {
                  const topic = live.topics[id];
                  const name = chat.displayName(live, id);
                  const where = topic?.group ? live.groups[topic.group]?.name : undefined;
                  return (
                    <li key={id} className="team-list__item">
                      <Avatar name={name} state={topic?.state} avatar={topic?.avatar} size={22} />
                      <span className="team-list__who">
                        <span className="team-list__name">{name}</span>
                        <TeamTags topic={id} />
                      </span>
                      {where && <span className="team-list__project mono muted">{where}</span>}
                      <Button variant="ghost" size="sm" label={`Remove ${name}`} icon={<X size={14} />} disabled={starting !== null} onClick={() => setMembers(members.filter((m) => m !== id))} />
                    </li>
                  );
                })}
              </ul>
            ) : (
              <p className="launch-choices__text muted small">No agents yet. It can start its own, or take some with Add to Manager.</p>
            )}
            <label className="launch-choices__label" htmlFor={`${listId}-request`}>
              Request
            </label>
            <textarea
              id={`${listId}-request`}
              value={request}
              onChange={(e) => setRequest(e.target.value)}
              rows={2}
              placeholder="What the team should get done (optional)"
              disabled={starting !== null}
              onKeyDown={(e) => {
                if (e.key === "Enter" && (e.metaKey || e.ctrlKey) && chosenProject && starting === null) {
                  e.preventDefault();
                  void start(chosenProject);
                }
              }}
            />
          </>
        )}
      </div>
      )}
      {simpleChosen ? (
        // Simple, in two steps: the project, then what to say to the agent there.
        <div className="field">
          <span className="field__label">Project</span>
          <div className="project-option is-chosen chosen-project">
            <Folder size={16} aria-hidden />
            <span className="project-option__text">
              <span className="project-option__name">{simpleChosen.name}</span>
            </span>
            <button type="button" className="link-button" disabled={starting !== null} onClick={() => setPlace(undefined)}>
              Change
            </button>
          </div>
        </div>
      ) : (
        <>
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
      <div className={cx("project-picker", lone && "is-lone")} id={listId} role="listbox" aria-label="Projects">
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
        {!projects && projectsError && !projectsLoading && (
          <button type="button" className="project-picker__more" onClick={() => setMaking(true)}>
            <Plus size={15} aria-hidden /> New project…
          </button>
        )}
        {projects && !shown.length && searching && <p className="muted project-picker__none">No project matches “{query.trim()}”.</p>}
        {projects && !projects.length && !searching && (
          <Empty title="No projects yet" action={<Button variant="primary" icon={<Plus size={16} />} onClick={() => setMaking(true)}>New project</Button>}>
            An agent starts in a project. Make one: empty, cloned from a URL, or one of your folders.
          </Empty>
        )}
        {shown.map((p, i) => {
          const isPlace = (managing || offersPlaces(p)) && place === p.name;
          const running = counts.get(p.name);
          return (
            <button
              type="button"
              role="option"
              id={`${listId}-${i}`}
              aria-selected={managing || offersPlaces(p) ? isPlace : i === highlighted}
              tabIndex={-1}
              key={launchKey(p)}
              className={cx("project-option", i === highlighted && "is-active", isPlace && "is-chosen")}
              disabled={starting !== null || !runs(p)}
              title={runs(p) ? undefined : `Its machine runs ${machineOnlyWords(harnesses)}`}
              onMouseMove={() => i !== highlighted && setActive(i)}
              onClick={() => pick(p)}
            >
              <Folder size={16} aria-hidden />
              <span className="project-option__text">
                <span className="project-option__name">{highlight(p.name, query)}</span>
                {p.chats ? <span className="muted small">{CHATS_NOTE}</span> : p.by ? <span className="muted small">Shared by {p.by}</span> : (!simple || projects!.filter((o) => o.name === p.name).length > 1) && <span className="mono muted">{highlight(shortPath(p.cwd), query)}</span>}
              </span>
              {!!running && <span className="project-option__live muted small num">{running} live</span>}
              {!runs(p) && <span className="project-option__live muted small">{machineOnlyWords(harnesses)}</span>}
              {!managing && !simple && starting === launchKey(p) ? (
                <Spinner label={`Starting an agent in ${p.name}`} />
              ) : !managing && !simple && p.name === project && !offersPlaces(p) ? (
                <span className="project-option__start">Start</span>
              ) : picking && place === p.name ? (
                <Check size={16} className="project-option__check" aria-hidden />
              ) : null}
            </button>
          );
        })}
      </div>
      {projects && lone && (
        <button type="button" className="project-picker__more" disabled={starting !== null} onClick={() => setOthers(true)}>
          <Folder size={15} aria-hidden /> Another Project…
        </button>
      )}
      {short && (
        <button type="button" className="project-picker__more" onClick={() => setAll(true)}>
          <ChevronDown size={15} aria-hidden /> Show all {found.length} projects
        </button>
      )}
      {/* The list ends with a way to make the project wanted. */}
      {!managing && projects && projects.length > 0 && (
        <button type="button" className="project-picker__more" disabled={starting !== null} onClick={() => setMaking(true)}>
          <Plus size={15} aria-hidden /> New project…
        </button>
      )}
        </>
      )}
      {startsOn && chosenProject && picking && (
        <div className="field">
          <span className="field__label">Place</span>
          <PlaceLine project={chosenProject} place={startsOn} onOpen={() => setPickingPlace(true)} />
        </div>
      )}
      {pickingPlace && chosenProject && startsOn && (
        <PlacePicker project={chosenProject} chosen={startsOn.place} onPick={(picked) => setPlacePick(picked === chosenProject.defaultPlace ? undefined : picked)} onClose={() => setPickingPlace(false)} />
      )}
      {making && (
        <ContainerDialog
          onClose={() => {
            setMaking(false);
            store.refreshProjects();
            void store.refreshContainers();
          }}
        />
      )}
      {simpleChosen && (
        <label className="field">
          <span className="field__label">First message</span>
          <textarea
            autoFocus
            value={firstMessage}
            onChange={(e) => setFirstMessage(e.target.value)}
            rows={3}
            placeholder="What should it do? (optional)"
            aria-label="First message"
            disabled={starting !== null}
            onKeyDown={(e) => {
              if (e.key === "Enter" && (e.metaKey || e.ctrlKey) && chosenProject && starting === null) {
                e.preventDefault();
                void start(chosenProject);
              }
            }}
          />
        </label>
      )}
      {!simple && <p className="muted small">{launchNote(placeKind, managing)}</p>}
    </Dialog>
  );
}
