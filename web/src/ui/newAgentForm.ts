// The new agent form's state, shared by its two layouts: what the owner picked, and the kit's answer to it.
import { useEffect, useMemo, useState } from "react";
import { type Choice, type LaunchProject, type LaunchProvider, type Login, launchKey } from "../kit/launch";
import { type Ask, type NewAgentForm, type ProjectRow, newAgentForm, projectRows } from "../kit/newAgent";
import { placesOf } from "../kit/places";
import type * as Wire from "../kit/wire";
import { readLocal, writeLocal } from "../model/storage";
import { store, useApp } from "../model/store";

const PROVIDER = "newAgentProvider";
const wire = (c: Choice): Wire.LaunchChoice => ({ ...(c.model ? { model: c.model } : {}), ...(c.effort ? { effort: c.effort } : {}) });
const choiceOf = (p: { model: string | null; effort: string | null }): Choice => ({ model: p.model ?? "", effort: p.effort ?? "" });
const same = (a: Choice, b: Choice) => a.model === b.model && a.effort === b.effort;

/** The project picked, as now listed; once it no longer is, as it was, gone. A share its sharer is only away from is still held. */
function heldProject(projects: readonly LaunchProject[] | undefined, picked: LaunchProject | undefined): LaunchProject | undefined {
  if (!picked) return undefined;
  const key = launchKey(picked);
  return projects?.find((p) => launchKey(p) === key) ?? (projects ? { ...picked, gone: true, unshared: !!picked.group && !store.state.groups[picked.group] } : picked);
}

/** The project the form starts in: the one picked, else the `first` it opened on, held as `picked` is when it opened `from` one. */
export function useChosenProject(projects: readonly LaunchProject[] | undefined, picked: LaunchProject | undefined, first: LaunchProject | undefined, from: boolean): LaunchProject | undefined {
  const [seen, setSeen] = useState<LaunchProject>();
  useEffect(() => {
    if (from && first) setSeen(first);
  }, [from, first]);
  return heldProject(projects, picked) ?? first ?? heldProject(projects, seen);
}

/** Whether one's own project's chats run in a sandbox; a shared one's do, at its sharer's. */
const inSandbox = (project: LaunchProject | undefined) => !!project && !project.group && store.sandboxGroup(project.name);

/** The app's own computer by name, once its worker says one. */
export function useOwnName(): string | undefined {
  return useApp((s) => s.ownWorkerName());
}

const NONE_CHOSEN = {};

/** What a manager's team chose, by harness, once read. */
function useTeamChosen(manager: string | undefined): Record<string, Wire.LaunchChoice> | undefined {
  const [chosen, setChosen] = useState<Record<string, Wire.LaunchChoice>>();
  const online = useApp((s) => s.link.kind === "online");
  useEffect(() => {
    if (!manager || !online) return;
    let alive = true;
    void store.teamChoices(manager).then((read) => alive && "choices" in read && setChosen(read.choices));
    return () => {
      alive = false;
    };
  }, [manager, online]);
  return chosen;
}

/** What the owner picked in a form but its project, for the form that takes its place. */
export interface NewAgentPicks {
  placed?: { project: string; place: string; seen?: Wire.ProjectPlace; /** The kinds of run then. */ runs?: readonly Wire.RunKind[]; /** The name typed for the new run it makes. */ runName?: string };
  provider: string;
  picks: { harness: string; login?: Login; choice: Choice; team: Choice };
  headless?: boolean;
}

/**
 * A new agent's form for `project`. A place picked belongs to its project: another starts on its own default. The harness
 * is remembered between forms; a login, model, effort and team belong to the harness they were picked for.
 */
export function useNewAgent({ project, manager, inTeam, place: startOn, back }: { project?: LaunchProject; manager: boolean; /** The manager whose team it joins. */ inTeam?: string; /** The place picked to begin with, in the project named. */ place?: { project: string; place: string }; /** What an earlier form had picked. */ back?: NewAgentPicks }) {
  const options = useApp((s) => s.launchOptions);
  const harnesses = useApp((s) => s.harnesses);
  const own = useOwnName();
  const workers = useApp((s) => s.workerList);
  const runWorkers = useMemo(() => workers.filter((w) => w.run).map((w) => w.name), [workers]);
  const key = project && launchKey(project);
  const sandbox = useApp(() => inSandbox(project));
  const [placed, setPlaced] = useState<NewAgentPicks["placed"]>(back ? back.placed : startOn);
  const [provider, setProvider] = useState(() => back?.provider ?? readLocal(PROVIDER, ""));
  const [picks, setPicks] = useState<NewAgentPicks["picks"]>(back?.picks ?? { harness: "", choice: { model: "", effort: "" }, team: { model: "", effort: "" } });
  const [headless, setHeadless] = useState<boolean | undefined>(back?.headless);
  const chosen = useTeamChosen(inTeam);
  const mine = placed && placed.project === key ? placed : undefined;
  const listed = mine && project && placesOf(project).find((p) => p.place === mine.place);
  // Kept as last listed: once it is gone, it reads as it did.
  useEffect(() => {
    if (listed) setPlaced((p) => (p && p.place === listed.place && p.seen !== listed ? { ...p, seen: listed, runs: project?.runs } : p));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [listed]);
  // A kind goes with the last worker that makes it: the place picked keeps its name and mark.
  const runs = (listed ? undefined : mine?.runs) ?? project?.runs;
  const asked = useMemo(() => (project && runs !== project.runs ? { ...project, runs } : project), [project, runs]);
  // Another project was picked: going back to the first starts on its default.
  useEffect(() => {
    if (key !== undefined) {
      setPlaced((p) => (p && p.project !== key ? undefined : p));
      setHeadless(undefined);
    }
  }, [key]);

  const joined = inTeam ? (chosen ?? NONE_CHOSEN) : undefined;
  const ask: Ask = useMemo(
    () => ({ project: asked, sandbox, place: mine?.place, seen: mine?.seen, runName: mine?.runName, runWorkers, provider, pickedFor: picks.harness, login: picks.login, pick: wire(picks.choice), team: wire(picks.team), manager, inTeam: joined, teamUnread: !!inTeam && !chosen, headless, own }),
    [asked, sandbox, mine?.place, mine?.seen, mine?.runName, runWorkers, provider, picks, manager, joined, inTeam, chosen, headless, own],
  );
  const form = useMemo(() => newAgentForm(ask, options, harnesses), [ask, options, harnesses]);
  /** The picks as the form keeps them, which a new one joins. */
  const kept = { harness: form.runs, login: form.login_dropped ? undefined : picks.login, choice: choiceOf(form.pick), team: choiceOf(form.team) };
  // What the form dropped stays dropped, back where it would stand too. In a sandbox the harness is the sandbox's, not the owner's.
  useEffect(() => {
    if (!form.settled) return;
    if (!form.sandbox && form.provider !== provider) setProvider(form.provider);
    if (kept.harness !== picks.harness || kept.login !== picks.login || !same(kept.choice, picks.choice) || !same(kept.team, picks.team)) setPicks(kept);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [form]);

  /** The harness's choices, its models those its login runs. */
  const choices = useMemo((): LaunchProvider | undefined => {
    const found = options?.providers.find((p) => p.provider === form.runs);
    return found && { ...found, models: found.models.filter((_, i) => form.models.includes(i)) };
  }, [options, form]);

  return {
    form,
    /** The harness picked, which a sandbox may not run: `form.provider` is the one it starts with. */
    provider,
    choices,
    /** All of it as it stands, for a form that takes this one's place. */
    picked: { placed: mine, provider, picks, headless } satisfies NewAgentPicks,
    choice: kept.choice,
    team: kept.team,
    /** The place picked once its project lists it no more, for its picker to show. */
    lostPlace: form.lost && form.place ? form.place : undefined,
    /** The kinds of run, the one picked among them once it is gone. */
    runs,
    /** The name typed for the new run the place shown makes. */
    runName: mine?.runName ?? "",
    nameRun: (runName: string) => key !== undefined && form.place && setPlaced({ project: key, place: form.place.place, seen: mine?.seen, runs: mine?.runs, runName }),
    /** Picked again, a place keeps what was typed for it. */
    pickPlace: (place: string) => {
      if (key === undefined || place === mine?.place) return;
      setPlaced({ project: key, place });
      setHeadless(undefined);
    },
    pickProvider: (value: string) => {
      if (form.harnesses.find((h) => h.id === value)?.reason) return;
      setProvider(value);
      setHeadless(undefined);
      writeLocal(PROVIDER, value);
    },
    pickHeadless: (value: boolean) => setHeadless(value),
    pickLogin: ({ provider, source }: Login) => setPicks({ ...kept, login: { provider, source } }),
    setChoice: (choice: Choice) => setPicks({ ...kept, choice }),
    setTeam: (team: Choice) => setPicks({ ...kept, team }),
    /** The form for a tap on another project's row: its own place. */
    formFor: (p: LaunchProject): NewAgentForm => (launchKey(p) === key ? form : newAgentForm({ ...ask, provider: form.provider, project: p, sandbox: inSandbox(p), place: undefined, seen: undefined, runName: undefined, headless: undefined }, options, harnesses)),
  };
}

/** Each project's row for the harness picked, `provider`, and the one the form shows, by the project's key. */
export function useProjectRows(projects: readonly LaunchProject[] | undefined, provider: string, shown: string, manager: boolean): (p: LaunchProject) => ProjectRow {
  const options = useApp((s) => s.launchOptions);
  const harnesses = useApp((s) => s.harnesses);
  const groups = useApp((s) => s.state.groups);
  const own = useOwnName();
  const rows = useMemo(() => {
    const list = projects ?? [];
    const read = projectRows(list.map((project) => ({ project, sandbox: inSandbox(project) })), { provider, shown, manager, own }, options, harnesses);
    return new Map(list.map((p, i) => [launchKey(p), read[i]]));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [projects, provider, shown, manager, own, options, harnesses, groups]);
  return (p) => rows.get(launchKey(p))!;
}
