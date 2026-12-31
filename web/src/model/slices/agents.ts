// Agents: project files, projects and launch options, their colours, history, launches, and each agent's actions.

import { KIT } from "../../kit/constants";
import { activity, displayName } from "../../kit/chatState";
import type * as Wire from "../../kit/wire";
import { readAsMembers } from "../../kit/group";
import { obj, str } from "../../kit/models";
import { type HistoryEntry, type ProjectSession, RESUME_WAIT, parseHistory, parseProjects, resumeKey, stillResuming, tagged } from "../../kit/support";
import { type PictureChoice, avatarArgs } from "../../kit/avatar";
import type { MentionChat, Mentionable } from "../../kit/mentions";
import { type Choice as LaunchPick, type LaunchProvider, type Login, choiceArgs, choiceSummary, namingFrom, parseChoiceChange, parseLaunchOptions, parseTeamChoices, teamChoiceArgs } from "../../kit/launch";
import { groupTitle } from "../../kit/sharing";
import { selectable } from "../../kit/teams";
import { parseColors, recolored } from "../../kit/colors";
import { type ProjectFile, changedRefusal, fileKey, parseProjectFiles } from "../../kit/projectFiles";
import { type AgentInfo, parseAgentInfo, providerName } from "../../kit/usage";
import { COMMANDS_TTL, parseCommands } from "../../kit/commands";
import { type RestartChange, restartOffersForce } from "../../kit/restart";
import { type AgentToast, type ToastSubject, agentToast, idleWords } from "../../kit/agentToasts";
import * as kit from "../../kit/rust";
import { placeFull } from "../../kit/rust";
import { type AppStore, type Outgoing, type RequestOutcome, type ChatCommands, uploads } from "../store";
import { RUN_WAIT } from "../store/types";
import type { VoiceNote } from "../recorder";
import { during } from "../unfinished";
import { uploads as uploaded } from "../upload";

/** Seconds a manager's start may take: Vendetta answers once the manager has taken its brief. */
export const MANAGER_TIMEOUT = 210;

/** A team change's answer when a manager was not told: why. */
const unnotified = (value: Record<string, unknown>): string | undefined => (value.notified === false ? (str(value.notice_error) ?? "it did not take the message") : undefined);

/** A new agent as the form gives it. */
type NewAgentArgs = { project?: string; cwd?: string; project_id?: string; place?: string; placement?: "headless" | "tmux" | "terminal"; provider?: string; model?: string; effort?: string; shown?: Wire.LaunchChoice; login?: Login; manager?: boolean; members?: string[]; task?: string; team?: Record<string, Wire.LaunchChoice>; group?: string; prompt?: string; ephemeral?: boolean; attachments?: Outgoing[]; voice?: VoiceNote; inTeam?: string; opens?: () => boolean };

export class AgentsSlice {
  /** The toast after an `agents` action, in the kit's words (`agent_toasts`). */
  sayAgent(this: AppStore, action: string, outcome: RequestOutcome | "unread", subject: ToastSubject = {}) {
    const said = outcome === "unread" ? agentToast(action, "unread") : agentToast(action, outcome.kind, outcome.kind === "done" ? "" : outcome.message, subject);
    if (!said) return;
    this.showSaid(said);
  }

  // MARK: Project files

  async refreshProjectFiles(this: AppStore): Promise<void> {
    const outcome = await this.call("agents", "project_files", undefined, 20);
    if (outcome.kind === "done") {
      this.projectFiles = parseProjectFiles(obj(outcome.value).files);
      this.changed();
    }
  }

  trustProject(this: AppStore, file: ProjectFile, trusted: boolean): Promise<RequestOutcome> {
    return fileAction(this, fileKey(file), "trust_project", { folder: file.folder, at: file.worker, trusted, hash: file.hash }, trusted ? `Trusted ${file.project}'s vendetta.toml` : `No longer trusting ${file.project}'s vendetta.toml`);
  }

  approveProjectItem(this: AppStore, file: ProjectFile, kind: string, id: string): Promise<RequestOutcome> {
    return fileAction(this, `${fileKey(file)} ${kind}:${id}`, "approve_project_item", { folder: file.folder, at: file.worker, kind, id, hash: file.hash }, `Approved ${id}`);
  }

  /** Starts agent `id` of `file`, or of the file a chat's declaration names. */
  startDeclared(this: AppStore, file: { folder: string; worker?: string }, id: string, name = id): Promise<RequestOutcome> {
    return fileAction(this, `${fileKey(file)} agent:${id}`, "start_declared", { folder: file.folder, at: file.worker, id }, `Starting ${name}`);
  }

  // MARK: Agents

  /** What the message box can @mention: every agent's chat and the open tasks. In a `group` its agents go by their names there, and what would read as one of them is left out. History supplies the harness a chat lacks. */
  mentionable(this: AppStore, group?: { topic: string; members: readonly { topic: string | null }[] }): Mentionable {
    // The list as the projects' pages show it, a move still on its way included.
    const { list, topics, groups } = this.view;
    const entries = new Map<string, HistoryEntry>();
    for (const entry of this.history ?? []) if (entry.topic && !entries.has(entry.topic)) entries.set(entry.topic, entry);
    const chats: MentionChat[] = [];
    for (const topic of Object.values(topics)) {
      const master = topic.id === list.master;
      // One Master, as the list has it.
      if (topic.master && !master) continue;
      if (topic.groupChat || group?.members.some((member) => member.topic === topic.id)) continue;
      const project = topic.group ? groups[topic.group] : undefined;
      const provider = topic.provider ?? entries.get(topic.id)?.provider;
      chats.push({
        topic: topic.id,
        title: master ? "Master" : displayName(this.state, topic.id),
        project: project && topic.group,
        projectTitle: project ? groupTitle(project) : "Other",
        computer: placeFull(this.workerNameOf(topic.worker), topic.sandbox?.name) ?? "",
        manager: this.managerNameOf(topic.id) ?? "",
        harness: provider ? providerName(provider) : "",
        state: topic.start ? "starting" : topic.state,
        activeMs: activity(this.state, topic),
      });
    }
    const open = (this.tasks?.tasks ?? []).filter((task) => task.status !== "done" && task.status !== "canceled");
    const asks = group && readAsMembers(this.state, group.topic, [...chats, ...open].map((it) => it.title));
    const offered = <T>(all: T[], from: number): T[] => (asks ? all.filter((_, at) => !asks.has(from + at)) : all);
    return { sections: (list.sections ?? []).map((section) => section.id), chats: offered(chats, 0), tasks: offered(open, chats.length).map(({ id, title, projectIds }) => ({ id, title, project: projectIds[0] ?? "Personal" })) };
  }

  async refreshProjects(this: AppStore): Promise<void> {
    this.projectsLoading = true;
    this.changed();
    const outcome = await this.call("agents", "projects", { etag: this.projects ? (this.projectsEtag ?? "") : "" });
    this.projectsLoading = false;
    if (outcome.kind === "done") {
      const read = tagged(outcome.value);
      if (!read.unchanged) this.projects = parseProjects(read.value);
      this.projectsEtag = this.projects ? read.etag : undefined;
      this.projectsError = undefined;
    } else {
      this.projectsError = outcome.message;
      this.showToast(outcome.message, true);
    }
    this.changed();
  }

  /** The record a project's page shows: by its group's record, else by name; none for another person's. */
  projectRecord(this: AppStore, project: string): ProjectSession | undefined {
    const id = Object.values(this.state.groups).find((g) => g.name === project && !g.sharedBy)?.projectId;
    return this.projects?.find((p) => !!p.id && (p.id === id || p.name === project));
  }

  /**
   * Sets a project record's name, colour, and default place, each given one
   * that differs (`project_set`), then reads the projects and colours again; a
   * renamed project's page follows its name (the worker moves its pin). False, with a toast, when refused.
   */
  async setProject(this: AppStore, project: ProjectSession, change: { name?: string; color?: number; defaultPlace?: string }): Promise<boolean> {
    if (!project.id) return false;
    const args: Record<string, unknown> = { id: project.id };
    const name = change.name?.trim();
    if (name && name !== project.name) args.name = name;
    if (change.color !== undefined && change.color !== project.color) args.color = change.color;
    if (change.defaultPlace && change.defaultPlace !== project.defaultPlace) args.default_place = change.defaultPlace;
    if (Object.keys(args).length === 1) return true;
    const outcome = await this.call("agents", "project_set", args);
    if (outcome.kind !== "done") this.showToast(outcome.kind === "uncertain" ? `${outcome.message} It may have changed.` : outcome.message, true);
    await Promise.all([this.refreshProjects(), this.refreshColors()]);
    if (outcome.kind !== "done") return false;
    if (typeof args.name === "string") {
      if (this.route.kind === "project" && this.route.project === project.name) this.show({ kind: "project", project: args.name }, true);
    }
    return true;
  }

  /** The app's own computer by name, once its worker says one. */
  ownWorkerName(this: AppStore): string | undefined {
    const own = this.pairedWorker;
    // Until its worker says its name, the server lists it by its id.
    const name = this.workerList.find((w) => w.id === own)?.name;
    return name && name !== own ? name : undefined;
  }

  /** Reads the providers' models and efforts a new agent can take; a request still out is not repeated. */
  async refreshLaunchOptions(this: AppStore): Promise<void> {
    // A second caller waits for the request already out.
    if (this.launchOptionsPending) return this.launchOptionsPending;
    this.launchOptionsPending = (async () => {
      const outcome = await this.call("agents", "options");
      // Without them, new agents start on their providers' defaults.
      if (outcome.kind === "done") this.launchOptions = namingFrom(parseLaunchOptions(outcome.value, this.harnesses), this.launchOptions);
      this.launchOptionsPending = undefined;
      this.changed();
    })();
    return this.launchOptionsPending;
  }

  /** Rereads the projects' colours; asked again while a read is out, it reads once more after it, and both callers wait for that. */
  refreshColors(this: AppStore): Promise<void> {
    if (this.colorsRead) {
      this.colorsStale = true;
      return this.colorsRead;
    }
    this.colorsRead = (async () => {
      do {
        this.colorsStale = false;
        this.colorsAt = Date.now();
        const outcome = await this.call("agents", "project_colors");
        if (outcome.kind === "done") this.projectColors = parseColors(outcome.value);
        this.changed();
      } while (this.colorsStale);
      this.colorsRead = undefined;
    })();
    return this.colorsRead;
  }

  /** The lists' project colours, read at most once a minute. */
  readColors(this: AppStore): void {
    if (this.link.kind !== "online" || this.colorsRead || Date.now() - this.colorsAt < 60_000) return;
    void this.refreshColors();
  }

  /** Gives a project, live or not, another of the 12 colors, shown at once, then rereads the colours. */
  async setProjectColor(this: AppStore, project: string, color: number, person?: string): Promise<boolean> {
    if (this.projectColors) {
      this.projectColors = recolored(this.projectColors, project, color, person);
      this.changed();
    }
    const outcome = await this.call("agents", "canvas_color", { project, color, ...(person ? { person } : {}) }, 20);
    if (outcome.kind !== "done") this.showToast(outcome.kind === "uncertain" ? `${outcome.message} The color may have changed.` : outcome.message, true);
    await this.refreshColors();
    return outcome.kind === "done";
  }

  async refreshHistory(this: AppStore): Promise<void> {
    this.historyLoading = true;
    this.changed();
    const outcome = await this.call("agents", "history", { etag: this.history ? (this.historyEtag ?? "") : "" });
    this.historyLoading = false;
    if (outcome.kind === "done") {
      const read = tagged(outcome.value);
      // Unchanged keeps what is held; one dropped meanwhile is read whole next time.
      if (!read.unchanged) this.history = parseHistory(read.value);
      this.historyEtag = this.history ? read.etag : undefined;
      this.historyError = undefined;
      this.settleStarting((this.history ?? []).map((entry) => ({ key: resumeKey(entry), state: entry.state })));
    } else {
      this.historyError = outcome.message;
    }
    this.changed();
  }

  /**
   * Ends what reads as starting once the server answers for it: resumes whose
   * chat or reported conversation is live, and new agents' chats that arrived.
   */
  settleStarting(this: AppStore, reported: { key: string; state: Wire.TopicState }[] = []): boolean {
    const resuming = stillResuming(this.resuming, this.state.topics, reported);
    const opening = [...this.opening].some((t) => this.state.topics[t]) ? new Set([...this.opening].filter((t) => !this.state.topics[t])) : this.opening;
    if (resuming === this.resuming && opening === this.opening) return false;
    this.resuming = resuming;
    this.opening = opening;
    return true;
  }

  /**
   * Starts a new agent and opens its chat as soon as Vendetta replies with it;
   * the chat shows the start (`Topic.start`) until the agent is ready. Never
   * retried. A manager also takes `members`, chats to put in its team, `task`,
   * the owner's request, and `team`, its members' model and effort. `inTeam`, a manager's
   * chat, starts either in that manager's team. `opens`, asked as it is
   * answered, says whether its chat may still open.
   */
  createAgent(this: AppStore, args: NewAgentArgs): Promise<RequestOutcome> {
    return during("A new agent is still being started here. Wait a moment.", this.startAgent(args));
  }

  async startAgent(this: AppStore, args: NewAgentArgs): Promise<RequestOutcome> {
    const from = location.hash;
    // Neither a project nor a folder: a chat, in a new folder in Chats.
    const payload: Record<string, unknown> = {};
    if (args.project) payload.project = args.project;
    if (args.cwd) payload.cwd = args.cwd;
    // A project record by its id, on the place the form shows.
    if (args.project_id) payload.project_id = args.project_id;
    if (args.place) payload.place = args.place;
    if (args.placement) payload.placement = args.placement;
    if (args.manager) {
      payload.manager = true;
      if (args.members?.length) payload.members = args.members;
      if (args.team && Object.keys(args.team).length) payload.team = args.team;
      const task = args.task?.trim();
      if (task) payload.task = task;
    }
    // Deleted once idle for the server's time, as the owner asked for this chat.
    if (args.ephemeral) payload.ephemeral = true;
    // A manager's chat: it starts in that manager's team.
    if (args.inTeam) payload.in_team = args.inTeam;
    // A project another person shares is named by its group: it starts in their sandbox.
    if (args.group) payload.group = args.group;
    if (args.provider) payload.provider = args.provider;
    if (args.model) payload.model = args.model;
    if (args.effort) payload.effort = args.effort;
    if (args.shown) payload.shown = args.shown;
    if (args.login) payload.login = args.login;
    // Its first message, a manager's request: photos and files with the text as their caption, or a voice note alone.
    const prompt = args.prompt?.trim();
    const files: Outgoing[] = args.voice ? [{ kind: "voice", mime: args.voice.mime, data: args.voice.data, fileName: args.voice.fileName, duration: args.voice.duration }] : (args.attachments ?? []);
    if (files.some(uploaded)) {
      // Videos and large files upload first; the request names them.
      try {
        await this.uploadFiles(files, (fraction) => {
          this.creatingUpload = fraction;
          this.changed();
        });
      } catch (error) {
        const message = error instanceof Error ? error.message : "It could not be uploaded.";
        this.showToast(message, true);
        return { kind: "failed", message };
      } finally {
        this.creatingUpload = undefined;
        this.changed();
      }
    }
    if (files.length) payload.attachments = await uploads(files);
    if (!args.manager && !args.voice && prompt) payload.prompt = prompt;
    // Vendetta checks everything, makes the chat, and replies at once; the agent starts after.
    const outcome = await this.call("agents", "create", payload, 60);
    if (outcome.kind !== "uncertain") for (const f of files) if (f.upload) this.videoUploads.cancel(f.upload);
    if (outcome.kind === "done") {
      const topic = str(obj(outcome.value).topic);
      // Someone who went elsewhere meanwhile stays there.
      if (topic && location.hash === from && (args.opens?.() ?? true)) {
        if (!this.state.topics[topic]) this.opening = new Set(this.opening).add(topic);
        this.show({ kind: "topic", topic });
      }
    } else if (outcome.kind === "failed") {
      // A refused start says why, without the server's code ("harness_denied: …").
      const message = agentToast("create", "failed", outcome.message)?.text ?? outcome.message;
      this.showToast(message, true);
      this.changed();
      return { ...outcome, message };
    } else this.sayAgent("create", outcome);
    this.changed();
    return outcome;
  }

  /** Runs a failed start again in the same chat (`agents retry`); the chat shows the new start. Never resent. */
  async retryStart(this: AppStore, topic: string): Promise<RequestOutcome> {
    if (this.startRetries.has(topic)) return { kind: "failed", message: "Already retrying" };
    this.startRetries = new Set(this.startRetries).add(topic);
    this.changed();
    const outcome = await this.call("agents", "retry", { topic }, 30);
    const left = new Set(this.startRetries);
    left.delete(topic);
    this.startRetries = left;
    this.sayAgent("retry", outcome);
    this.changed();
    return outcome;
  }

  /** Adds the agent behind `manager` to the chats' managers, which Vendetta tells; they keep the others. Never retried. */
  async assignAgents(this: AppStore, manager: string, members: string[]): Promise<RequestOutcome> {
    const outcome = await this.call("agents", "assign", { manager, members }, 60);
    const value = outcome.kind === "done" ? obj(outcome.value) : {};
    this.sayAgent("assign", outcome, { name: displayName(this.state, manager), count: members.length, unnotified: unnotified(value) });
    return outcome;
  }

  /** What the agents of the manager behind a chat run with, by provider. A read: the dialog shows a failure. */
  async teamChoices(this: AppStore, topic: string): Promise<{ choices: Record<string, Wire.LaunchChoice> } | { error: string }> {
    const outcome = await this.call("agents", "team_choices", { topic }, 30);
    const choices = outcome.kind === "done" ? parseTeamChoices(outcome.value) : undefined;
    if (choices) return { choices };
    return { error: outcome.kind === "done" ? "The server sent team choices this client cannot read" : outcome.message };
  }

  /**
   * Replaces what the manager behind a chat runs one provider's agents with: the
   * whole pair, a part left out going back to the config. Replies with every
   * provider's choice; never retried, so an uncertain one says to check.
   */
  async setTeamChoice(this: AppStore, topic: string, provider: string, choice: LaunchPick): Promise<{ choices: Record<string, Wire.LaunchChoice> } | { error: string }> {
    const outcome = await this.call("agents", "set_team_choice", teamChoiceArgs(topic, provider, choice), 30);
    const choices = outcome.kind === "done" ? parseTeamChoices(outcome.value) : undefined;
    if (choices) return { choices };
    if (outcome.kind === "done") return { error: "The server sent team choices this client cannot read; reopen this to check." };
    return { error: outcome.kind === "uncertain" ? `${outcome.message} It may have changed; reopen this to check.` : outcome.message };
  }

  /**
   * Moves the running agent behind a chat to another model or effort, sending
   * only the part chosen; the toast says what it runs on now, or when it will,
   * or why not. Never retried.
   */
  async setAgentChoice(this: AppStore, topic: string, choice: LaunchPick, provider?: LaunchProvider): Promise<boolean> {
    const outcome = await this.call("agents", "set_choice", { topic, ...choiceArgs(choice) }, 30);
    const change = outcome.kind === "done" ? parseChoiceChange(outcome.value) : undefined;
    if (change) this.sayAgent("set_choice", outcome, { on: change.switching === true, detail: choiceSummary(change, provider) });
    else this.sayAgent("set_choice", outcome.kind === "done" ? "unread" : outcome);
    return !!change;
  }

  /**
   * Takes chats out of `manager`'s team, or without it out of every team, and
   * dissolves the teams of managers among them in none; their managers are told.
   * Never retried.
   */
  async releaseAgents(this: AppStore, topics: string[], manager?: string): Promise<RequestOutcome> {
    const outcome = await this.call("agents", "release", { topics, ...(manager ? { manager } : {}) }, 60);
    const value = outcome.kind === "done" ? obj(outcome.value) : {};
    const dismissed = Array.isArray(value.dismissed) && value.dismissed.length > 0;
    this.sayAgent("release", outcome, { name: manager ? displayName(this.state, manager) : "", on: !!manager, detail: dismissed ? "dismissed" : "", unnotified: unnotified(value) });
    return outcome;
  }

  /**
   * Sets a chat's managers to exactly these chats, `[]` for none; each manager
   * added or removed is told. A link that would make an agent its own manager is
   * refused, changing nothing: the outcome says why. Never retried.
   */
  async setManagers(this: AppStore, topic: string, managers: string[]): Promise<RequestOutcome> {
    const outcome = await this.call("agents", "managers", { topic, managers }, 60);
    const value = outcome.kind === "done" ? obj(outcome.value) : {};
    // A refusal is the dialog's to say.
    if (outcome.kind !== "failed") this.sayAgent("managers", outcome, { name: managers[0] ? displayName(this.state, managers[0]) : "", count: managers.length, unnotified: unnotified(value) });
    return outcome;
  }

  // MARK: Selection

  /** Starts choosing agents on the chat list, with these chosen. */
  startSelecting(this: AppStore, chosen: string[] = []) {
    this.selection = chosen.filter((id) => selectable(this.state.topics[id]));
    this.changed();
  }

  endSelecting(this: AppStore) {
    if (!this.selection) return;
    this.selection = undefined;
    this.changed();
  }

  /** Chooses these agents, or with `on` false leaves them out; the Master never. */
  select(this: AppStore, ids: string[], on: boolean) {
    const current = this.selection ?? [];
    const chosen = ids.filter((id) => selectable(this.state.topics[id]));
    this.selection = on ? [...current, ...chosen.filter((id) => !current.includes(id))] : current.filter((id) => !chosen.includes(id));
    this.changed();
  }

  /** Names a chat's agent for every app; an empty name restores its own title.
   *  The new title arrives with the chat's next topic event. */
  async renameAgent(this: AppStore, topic: string, name: string) {
    this.renaming = new Set(this.renaming).add(topic);
    this.changed();
    const outcome = await this.call("agents", "rename", { topic, name });
    const renaming = new Set(this.renaming);
    renaming.delete(topic);
    this.renaming = renaming;
    if (outcome.kind !== "done") this.showToast(outcome.message, true);
    this.changed();
  }

  /** What a chat's agent's own records say about its model, context, and usage.
   *  A read: a failure is a toast, and the dialog shows it too. */
  async agentInfo(this: AppStore, topic: string, quiet = false): Promise<{ info: AgentInfo } | { error: string }> {
    const outcome = await this.call("agents", "info", { topic }, 30);
    const info = outcome.kind === "done" ? parseAgentInfo(outcome.value) : undefined;
    if (info) return { info };
    const error = outcome.kind === "done" ? "The server sent usage this client cannot read" : outcome.message;
    if (!quiet) this.showToast(error, true);
    return { error };
  }

  /** Asks for a chat's slash commands, unless a list from the last ten minutes is
   *  here or one is on its way; an old list shows until the new one comes. A read:
   *  a failure shows no commands and no toast, and the next ask tries again. */
  async loadCommands(this: AppStore, topic: string) {
    const known = this.commands.get(topic);
    if (known?.loading) return;
    if (known?.list && known.at !== undefined && Date.now() - known.at < COMMANDS_TTL) return;
    const generation = this.commandsGeneration;
    setCommands(this, topic, { ...known, loading: true });
    const outcome = await this.call("agents", "commands", { topic }, 30);
    if (generation !== this.commandsGeneration) return;
    const list = outcome.kind === "done" ? parseCommands(outcome.value) : undefined;
    setCommands(this, topic, list ? { list, at: Date.now(), loading: false } : { loading: false });
  }

  dropCommands(this: AppStore) {
    this.commandsGeneration++;
    this.commands = new Map();
  }

  /** Sets a chat's picture for every app, or removes it with `null`; the chat's
   *  topic event brings it. True once Vendetta took it; a failure is a toast. */
  async setAvatar(this: AppStore, topic: string, choice: PictureChoice): Promise<boolean> {
    const outcome = await this.call("agents", "avatar", avatarArgs(topic, choice), 30);
    if (outcome.kind === "done") return true;
    this.showToast(outcome.kind === "uncertain" ? `${outcome.message} The picture may have changed.` : outcome.message, true);
    return false;
  }

  /** Mutes or unmutes a chat's agent for every app; the chat's topic event brings the change. Never resent. */
  async muteAgent(this: AppStore, topic: string, muted: boolean): Promise<RequestOutcome> {
    this.muting = new Set(this.muting).add(topic);
    this.changed();
    const outcome = await this.call("agents", "mute", { topic, muted }, 20);
    const muting = new Set(this.muting);
    muting.delete(topic);
    this.muting = muting;
    this.sayAgent("mute", outcome, { name: displayName(this.state, topic), on: muted });
    this.changed();
    return outcome;
  }

  /** Sets whether a manager's replies to team updates alert you, for every app; its topic event brings the change. Never resent. */
  async setTeamUpdates(this: AppStore, topic: string, on: boolean): Promise<RequestOutcome> {
    this.teamUpdating = new Set(this.teamUpdating).add(topic);
    this.changed();
    const outcome = await this.call("agents", "set_team_updates", { topic, on }, 20);
    const updating = new Set(this.teamUpdating);
    updating.delete(topic);
    this.teamUpdating = updating;
    this.sayAgent("set_team_updates", outcome, { name: displayName(this.state, topic), on });
    this.changed();
    return outcome;
  }

  /** Reads the global Manager updates setting. */
  async loadManagerUpdates(this: AppStore): Promise<void> {
    const outcome = await this.call("agents", "team_updates", {}, 20);
    const on = outcome.kind === "done" ? (outcome.value as { on?: unknown }).on : undefined;
    if (typeof on === "boolean" && on !== this.managerUpdates) {
      this.managerUpdates = on;
      this.changed();
    }
  }

  /** Sets the global Manager updates setting; reverts to what Vendetta holds when it fails. */
  async setManagerUpdates(this: AppStore, on: boolean): Promise<void> {
    const before = this.managerUpdates;
    this.managerUpdates = on;
    this.changed();
    const outcome = await this.call("agents", "set_team_updates", { on }, 20);
    if (outcome.kind === "done") {
      const held = (outcome.value as { on?: unknown }).on;
      if (typeof held === "boolean") this.managerUpdates = held;
    } else {
      this.managerUpdates = before;
      this.showToast(outcome.message, true);
      await this.loadManagerUpdates();
    }
    this.changed();
  }

  /** Hides a chat from the list until `untilMs` (`agents snooze`); its topic event brings the change. Never resent. */
  async snoozeAgent(this: AppStore, topic: string, untilMs: number): Promise<RequestOutcome> {
    const outcome = await this.call("agents", "snooze", { topic, until_ms: untilMs }, 20);
    const at = new Date(untilMs).toLocaleString(undefined, { weekday: "short", hour: "numeric", minute: "2-digit" });
    this.lifecycleToast(outcome, `Snoozed ${displayName(this.state, topic)} until ${at}`, "Couldn't snooze");
    return outcome;
  }

  /** Brings a snoozed chat back now. */
  async unsnoozeAgent(this: AppStore, topic: string): Promise<RequestOutcome> {
    const outcome = await this.call("agents", "unsnooze", { topic }, 20);
    this.lifecycleToast(outcome, `${displayName(this.state, topic)} is back`, "Couldn't unsnooze");
    return outcome;
  }

  /** Settles a chat, or opens it again. */
  async settleAgent(this: AppStore, topic: string, settled: boolean): Promise<RequestOutcome> {
    const outcome = await this.call("agents", settled ? "settle" : "unsettle", { topic }, 20);
    const name = displayName(this.state, topic);
    this.lifecycleToast(outcome, settled ? `Settled ${name}` : `${name} is back`, settled ? "Couldn't settle" : "Couldn't unsettle");
    return outcome;
  }

  lifecycleToast(this: AppStore, outcome: RequestOutcome, done: string, failed: string) {
    if (outcome.kind === "done") this.showToast(done, false);
    else this.showToast(outcome.kind === "failed" && outcome.message ? outcome.message : failed, true);
  }

  /**
   * Keeps a conversation from auto-delete, or no longer, for every app: by its chat,
   * or a history entry without one by its key. The chat's topic event brings the
   * change; history is read again for the rest. Never resent.
   */
  async keepAgent(this: AppStore, target: { topic: string } | { conversationKey: string; title: string }, kept: boolean): Promise<RequestOutcome> {
    const key = "topic" in target ? target.topic : target.conversationKey;
    this.keeping = new Set(this.keeping).add(key);
    this.changed();
    const args = "topic" in target ? { topic: target.topic, kept } : { conversation_key: target.conversationKey, kept };
    const outcome = await this.call("agents", "keep", args, 20);
    const keeping = new Set(this.keeping);
    keeping.delete(key);
    this.keeping = keeping;
    const name = "topic" in target ? displayName(this.state, target.topic) : target.title;
    this.sayAgent("keep", outcome, { name, on: kept, detail: "topic" in target ? "the chat" : "History" });
    this.changed();
    if (this.history && outcome.kind !== "failed") void this.refreshHistory();
    return outcome;
  }

  /**
   * Makes a conversation ephemeral, deleted once idle for the server's time, or no
   * longer, for every app: by its chat, or a history entry by its key. Ephemeral and
   * kept exclude each other; the server clears the other. Never resent.
   */
  async ephemeralAgent(this: AppStore, target: { topic: string } | { conversationKey: string; title: string }, ephemeral: boolean): Promise<RequestOutcome> {
    const key = "topic" in target ? target.topic : target.conversationKey;
    this.ephemeraling = new Set(this.ephemeraling).add(key);
    this.changed();
    const args = "topic" in target ? { topic: target.topic, ephemeral } : { conversation_key: target.conversationKey, ephemeral };
    const outcome = await this.call("agents", "ephemeral", args, 20);
    const busy = new Set(this.ephemeraling);
    busy.delete(key);
    this.ephemeraling = busy;
    const name = "topic" in target ? displayName(this.state, target.topic) : target.title;
    this.sayAgent("ephemeral", outcome, { name, on: ephemeral, detail: idleWords(this.launchOptions?.ephemeral_after_ms ?? 30 * 60_000) });
    this.changed();
    if (this.history && outcome.kind !== "failed") void this.refreshHistory();
    return outcome;
  }

  /** Ends a chat's agent with the core's guarded shutdown: nothing is typed to it
   *  or added to the chat, whose topic event then shows it exited. Sent again
   *  once, under its own ID, only when its connection dropped unanswered. */
  async stopAgent(this: AppStore, topic: string): Promise<RequestOutcome> {
    this.stopping = new Set(this.stopping).add(topic);
    this.changed();
    // Vendetta answers once the agent has exited, or `{stopping: true}` when it runs on: its
    // topic's `stoppingMs` then shows it stopping, and Force stop after a while.
    const outcome = await this.call("agents", "stop", { topic }, RUN_WAIT);
    const stopping = new Set(this.stopping);
    stopping.delete(topic);
    this.stopping = stopping;
    // Why what it was doing goes on without it.
    this.sayAgent("stop", outcome, { detail: outcome.kind === "done" ? str(obj(outcome.value).continues) : undefined });
    this.changed();
    return outcome;
  }

  /** Ends the process a Stop reached that did not exit, with SIGKILL; refused when the
   *  chat's agent is another run. Its topic event then shows it exited. Never resent. */
  async forceStopAgent(this: AppStore, topic: string): Promise<RequestOutcome> {
    this.forceStopping = new Set(this.forceStopping).add(topic);
    this.changed();
    const outcome = await this.call("agents", "force_stop", { topic }, RUN_WAIT);
    const busy = new Set(this.forceStopping);
    busy.delete(topic);
    this.forceStopping = busy;
    this.sayAgent("force_stop", outcome);
    this.changed();
    return outcome;
  }

  /** Stops a chat's agent and resumes its conversation in the same chat on the harness
   *  build a launch starts now; messages it still held are sent again once it takes input.
   *  `change` names what it goes on with instead: headless or a terminal, another login.
   *  A `busy:` refusal (it works, or a question or approval is open) shows no toast: the
   *  caller asks, then sends it again with `force`. Never resent. */
  async restartAgent(this: AppStore, topic: string, force = false, { headless, login }: RestartChange = {}): Promise<RequestOutcome> {
    if (this.restarting.has(topic)) return { kind: "failed", message: "Already restarting." };
    this.restarting = new Set(this.restarting).add(topic);
    this.changed();
    const args: Record<string, unknown> = { topic };
    if (force) args.force = true;
    if (headless !== undefined) args.headless = headless;
    if (login) args.login = { provider: login.provider, source: login.source };
    const outcome = await this.call("agents", "restart", args, RUN_WAIT);
    const restarting = new Set(this.restarting);
    restarting.delete(topic);
    this.restarting = restarting;
    // A refusal that offers Force restart is the caller's to ask about.
    if (outcome.kind !== "failed" || force || !restartOffersForce(outcome.message)) this.sayAgent("restart", outcome, { name: displayName(this.state, topic), detail: outcome.kind === "done" ? str(obj(outcome.value).continues) : undefined, headless, login: login?.label });
    this.changed();
    return outcome;
  }

  /** Ends the turn a chat's agent is working on, as Escape does in its terminal; the
   *  agent keeps running, and its topic event then shows it ready. Nothing is added
   *  to the chat. Sent again once, under its own ID, only when its connection
   *  dropped unanswered. */
  async interruptAgent(this: AppStore, topic: string): Promise<RequestOutcome> {
    this.interrupting = new Set(this.interrupting).add(topic);
    this.changed();
    const outcome = await this.call("agents", "interrupt", { topic }, 30);
    const interrupting = new Set(this.interrupting);
    interrupting.delete(topic);
    this.interrupting = interrupting;
    if (outcome.kind !== "done") this.sayAgent("interrupt", outcome);
    else {
      // A group's members say themselves that theirs stopped.
      const last = this.state.topics[topic]?.groupChat ? undefined : this.state.messages[topic]?.at(-1);
      if (last) this.interrupted = new Map(this.interrupted).set(topic, last.id);
    }
    this.changed();
    return outcome;
  }

  // MARK: Groups

  /** Makes a group of `agents`, each by its chat, and opens it. Its id is made here, so asking again never makes a second one. */
  async createGroup(this: AppStore, group: string, title: string, agents: { topic: string; name: string }[]): Promise<RequestOutcome> {
    const from = location.hash;
    const outcome = await this.call("agents", "group_create", { group, title, agents }, 60);
    const topic = outcome.kind === "done" ? str(obj(outcome.value).topic) : undefined;
    if (topic && location.hash === from) {
      if (!this.state.topics[topic]) this.opening = new Set(this.opening).add(topic);
      this.show({ kind: "topic", topic });
      this.changed();
    }
    return outcome;
  }

  /** Changes who is in a group, or what one of them is asked; what it became comes with the chat's own event. */
  async changeGroup(this: AppStore, action: "group_add" | "group_add_person" | "group_leave" | "group_remove" | "group_rename_member" | "group_ask_again" | "group_cancel_ask" | "interrupt", args: { topic: string; [key: string]: unknown }): Promise<RequestOutcome> {
    const outcome = await this.call("agents", action, args, 30);
    if (outcome.kind !== "done") this.sayAgent(action, outcome);
    return outcome;
  }

  /** Resumes an exited conversation from history. Launches are never retried. */
  async resumeAgent(this: AppStore, entry: HistoryEntry): Promise<RequestOutcome> {
    // It reads as starting from now on, here and in its chat.
    const key = resumeKey(entry);
    this.resuming = new Map(this.resuming).set(key, { key, topic: entry.topic, since: Date.now() });
    this.changed();
    setTimeout(() => this.settleStarting() && this.changed(), RESUME_WAIT);
    const outcome = await this.call("agents", "resume", { id: entry.id }, RUN_WAIT);
    if (outcome.kind === "failed" && this.resuming.has(key)) {
      const resuming = new Map(this.resuming);
      resuming.delete(key);
      this.resuming = resuming;
    }
    if (outcome.kind === "done") {
      this.sayAgent("resume", outcome, { name: entry.title || "the conversation" });
      const topic = entry.topic;
      if (topic && !this.state.messages[topic]?.length) {
        this.awaitingHistory = new Set(this.awaitingHistory).add(topic);
        this.changed();
        // History may never come, such as for providers without transcripts.
        setTimeout(() => {
          const awaiting = new Set(this.awaitingHistory);
          if (awaiting.delete(topic)) {
            this.awaitingHistory = awaiting;
            this.changed();
          }
        }, 30_000);
      }
    } else this.sayAgent("resume", outcome);
    this.refreshHistory();
    return outcome;
  }

  /**
   * Deletes the agents the owner confirmed where they chose Delete, one at a time:
   * each by its chat, or a history entry without one by its conversation key. The
   * server stops a live idle agent first, then deletes its conversation and chats;
   * a refusal changes nothing. Never resent. Says how it went in one toast.
   */
  async deleteAgents(this: AppStore, targets: DeleteTarget[]): Promise<void> {
    const keyOf = (t: DeleteTarget) => t.topic ?? t.conversationKey ?? "";
    this.deleting = new Set([...this.deleting, ...targets.map(keyOf)]);
    this.changed();
    const deleted: { title: string; continues?: string }[] = [];
    const waiting: { title: string; computer?: string; kept: boolean }[] = [];
    const stayed: { title: string; why: string; uncertain: boolean }[] = [];
    for (const target of targets) {
      const outcome = await this.call("agents", "delete", { ...(target.topic ? { topic: target.topic } : { conversation_key: target.conversationKey }), waits: true }, RUN_WAIT);
      const rest = new Set(this.deleting);
      rest.delete(keyOf(target));
      this.deleting = rest;
      if (outcome.kind === "done" && obj(outcome.value).waits === true) {
        // Its computer is off: the chat stays, and says so itself.
        waiting.push({ title: target.title, computer: str(obj(outcome.value).computer), kept: !!target.topic && !!this.state.topics[target.topic]?.kept });
      } else if (outcome.kind === "done") {
        // Why what it was doing goes on without it.
        deleted.push({ title: target.title, continues: str(obj(outcome.value).continues) });
        const key = str(obj(outcome.value).conversation_key) ?? target.conversationKey;
        // Its entry goes now; its app chat goes with the server's topic_deleted.
        this.history = this.history?.filter((e) => !(key && e.conversationKey === key) && !(target.topic && e.topic === target.topic));
      } else stayed.push({ title: target.title, why: agentToast("delete", outcome.kind, outcome.message)?.text ?? outcome.message, uncertain: outcome.kind === "uncertain" });
      this.changed();
    }
    const said = JSON.parse(kit.launchDeletionOutcome(JSON.stringify(deleted), JSON.stringify(waiting), JSON.stringify(stayed))) as AgentToast;
    this.showSaid(said);
    this.refreshHistory();
  }

  /** Takes back a chat's deletion that waits for its computer; or, once that computer refused it, puts its note away. Never resent. */
  async takeBackDeletion(this: AppStore, topic: string): Promise<void> {
    if (this.takingBack.has(topic)) return;
    const refused = this.state.topics[topic]?.deletion?.state === "refused";
    this.takingBack = new Set(this.takingBack).add(topic);
    this.changed();
    const outcome = await this.call("agents", "take_back_deletion", { topic }, 20);
    const rest = new Set(this.takingBack);
    rest.delete(topic);
    this.takingBack = rest;
    this.sayAgent("take_back_deletion", outcome, { name: displayName(this.state, topic), on: refused });
    this.changed();
  }

  /** Cancels move status polls and drops moving state for one chat, or all chats when omitted. */
  clearMoving(this: AppStore, topic?: string) {
    if (topic !== undefined) {
      const clear = this.movePollers.get(topic);
      if (clear) {
        clearTimeout(clear);
        this.movePollers.delete(topic);
      }
      if (this.movingChats.has(topic)) {
        const next = new Map(this.movingChats);
        next.delete(topic);
        this.movingChats = next;
      }
      return;
    }
    for (const timer of this.movePollers.values()) clearTimeout(timer);
    this.movePollers.clear();
    if (this.movingChats.size) this.movingChats = new Map();
  }

  /** Moves a chat to another linked computer, or checks how a move stands when `to` is omitted. */
  async moveAgent(
    this: AppStore,
    topic: string,
    opts: { to?: string; knowing?: "copy_lacks" | "copy_unclear"; project?: string; from?: string; onlyMoving?: boolean; stop?: "when_done" | "now" } = {},
  ): Promise<RequestOutcome> {
    const args: Record<string, unknown> = { topic };
    if (opts.to) args.to = opts.to;
    if (opts.knowing) args.knowing = opts.knowing;
    if (opts.project) args.project = opts.project;
    if (opts.onlyMoving) args.only_moving = true;
    if (opts.stop) args.stop = opts.stop;
    const outcome = await this.call("agents", "move", args, opts.to ? 100 : 35);
    const clear = this.movePollers.get(topic);
    if (clear) {
      clearTimeout(clear);
      this.movePollers.delete(topic);
    }
    const schedule = () => {
      this.movePollers.set(
        topic,
        setTimeout(() => {
          this.movePollers.delete(topic);
          if (this.movingChats.has(topic)) void this.moveAgent(topic);
        }, 2_000),
      );
    };
    if (outcome.kind === "done") {
      const value = obj(outcome.value);
      const state = str(value.state);
      const computer = str(value.computer) ?? opts.to ?? "";
      const waiting = str(value.waiting);
      const trouble = str(value.trouble);
      const prev = this.movingChats.get(topic);
      if (state === "moving" || state === "waiting") {
        const rawFrom = opts.from ?? prev?.from;
        const from = rawFrom && rawFrom !== computer ? rawFrom : undefined;
        const next = new Map(this.movingChats);
        next.set(topic, { to: computer, from, state, waiting, trouble });
        this.movingChats = next;
        schedule();
      } else if (this.movingChats.has(topic)) {
        const next = new Map(this.movingChats);
        next.delete(topic);
        this.movingChats = next;
      }
      this.changed();
    } else if (outcome.kind === "failed" && outcome.message === "Unsupported agent action") {
      this.moveUnsupported = true;
      this.changed();
    } else if (this.movingChats.has(topic) && !this.moveUnsupported) {
      // A momentary disconnect or failed give-up must not freeze the moving banner.
      schedule();
    }
    return outcome;
  }

  /** Gives up a move under way by moving the chat back to the computer it left. */
  async giveUpMove(this: AppStore, topic: string): Promise<void> {
    const cur = this.movingChats.get(topic);
    if (!cur?.from || cur.busy) return;
    const next = new Map(this.movingChats);
    next.set(topic, { ...cur, busy: true });
    this.movingChats = next;
    this.changed();
    const outcome = await this.moveAgent(topic, { to: cur.from, onlyMoving: true });
    if (outcome.kind !== "done") {
      const latest = this.movingChats.get(topic);
      if (latest) {
        const updated = new Map(this.movingChats);
        updated.set(topic, { ...latest, busy: false });
        this.movingChats = updated;
      }
      const message =
        outcome.kind === "uncertain"
          ? `${outcome.message} It may have happened; check the chat before trying again.`
          : outcome.message;
      this.showToast(message, true);
      this.changed();
      if (outcome.kind === "uncertain") void this.moveAgent(topic);
    }
  }
}

/**
 * One owner action on a project file: trusting or untrusting its folder,
 * approving what a trusted file added, or starting a paused or failed
 * declared agent. Trust and approval carry the hash the owner was shown; a
 * file changed since is reread and said so. Never resent.
 */
async function fileAction(store: AppStore, key: string, action: string, args: Record<string, unknown>, success: string): Promise<RequestOutcome> {
  store.fileBusy = new Set(store.fileBusy).add(key);
  store.changed();
  const outcome = await store.call("agents", action, args, 30);
  const busy = new Set(store.fileBusy);
  busy.delete(key);
  store.fileBusy = busy;
  if (outcome.kind === "done") store.showToast(success);
  else if (outcome.kind === "failed" && changedRefusal(outcome.message)) store.showToast(KIT.changedMessage, true);
  else if (outcome.kind === "failed") store.showToast(outcome.message, true);
  else store.showToast(`${outcome.message} It may have changed; the project shows which.`, true);
  store.changed();
  if (outcome.kind !== "done") void store.refreshProjectFiles();
  return outcome;
}

function setCommands(store: AppStore, topic: string, entry: ChatCommands) {
  store.commands = new Map(store.commands).set(topic, entry);
  store.changed();
}

/** What the owner chose to delete: a chat, or a history entry without one, and the name its toast says. */
export interface DeleteTarget {
  topic?: string;
  conversationKey?: string;
  title: string;
}
