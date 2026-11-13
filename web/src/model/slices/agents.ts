// Agents: project files, projects and launch options, the overview, history, launches, and each agent's actions.

import * as chat from "../../kit/chatState";
import { displayName } from "../../kit/chatState";
import type * as Wire from "../../kit/wire";
import { obj, str } from "../../kit/models";
import { type HistoryEntry, LAUNCH_WAIT, type Launch, RESUME_WAIT, claimLaunches, launchedChat, launchesSeeing, parseHistory, parseProjects, resumeKey, stillResuming } from "../../kit/support";
import { type PictureChoice, avatarArgs } from "../../kit/avatar";
import { type Mention, agentMention, taskMention } from "../../kit/mentions";
import { type Choice as LaunchPick, parseLaunchOptions, parseTeamChoices, teamChoiceArgs } from "../../kit/launch";
import { count, selectable } from "../../kit/teams";
import { parseOverview } from "../../kit/overview";
import { recolored } from "../../kit/colors";
import { type ProjectFile, changedRefusal, parseProjectFiles } from "../../kit/projectFiles";
import { type AgentInfo, parseAgentInfo } from "../../kit/usage";
import { COMMANDS_TTL, parseCommands } from "../../kit/commands";
import { type AppStore, type Outgoing, type RequestOutcome, type ChatCommands, uploads } from "../store";
import type { VoiceNote } from "../recorder";
import { uploads as uploaded } from "../upload";

/** Seconds a manager's start may take: Muxscope answers once the manager has taken its brief. */
export const MANAGER_TIMEOUT = 210;

export class AgentsSlice {
  // MARK: Project files

  async refreshProjectFiles(this: AppStore): Promise<void> {
    const outcome = await this.call("agents", "project_files", undefined, 20);
    if (outcome.kind === "done") {
      this.projectFiles = parseProjectFiles(obj(outcome.value).files);
      this.changed();
    }
  }

  trustProject(this: AppStore, file: ProjectFile, trusted: boolean): Promise<RequestOutcome> {
    return fileAction(this, file.folder, "trust_project", { folder: file.folder, trusted, hash: file.hash }, trusted ? `Trusted ${file.project}’s muxscope.toml` : `No longer trusting ${file.project}’s muxscope.toml`);
  }

  approveProjectItem(this: AppStore, file: ProjectFile, kind: string, id: string): Promise<RequestOutcome> {
    return fileAction(this, `${file.folder} ${kind}:${id}`, "approve_project_item", { folder: file.folder, kind, id, hash: file.hash }, `Approved ${id}`);
  }

  startDeclared(this: AppStore, folder: string, id: string, name = id): Promise<RequestOutcome> {
    return fileAction(this, `${folder} agent:${id}`, "start_declared", { folder, id }, `Starting ${name}`);
  }

  // MARK: Agents

  /** Agents and open tasks the message box can @mention. History supplies each chat's provider. */
  mentions(this: AppStore): Mention[] {
    const tree = chat.tree(this.state);
    const entries = new Map<string, HistoryEntry>();
    for (const entry of this.history ?? []) if (entry.topic && !entries.has(entry.topic)) entries.set(entry.topic, entry);
    const found: Mention[] = [];
    if (tree.master) {
      const entry = entries.get(tree.master.id);
      found.push(agentMention(tree.master.id, "Master", undefined, entry?.provider));
    }
    for (const section of tree.sections) {
      for (const topic of section.topics) {
        const entry = entries.get(topic.id);
        // A member listed beneath its manager may run in another project.
        const project = (topic.group && this.state.groups[topic.group]?.name) || section.title;
        found.push(agentMention(topic.id, displayName(this.state, topic.id), project, entry?.provider));
      }
    }
    for (const task of this.tasks?.tasks ?? []) if (task.status !== "done" && task.status !== "canceled") found.push(taskMention(task));
    return found;
  }

  async refreshProjects(this: AppStore): Promise<void> {
    this.projectsLoading = true;
    this.changed();
    const outcome = await this.call("agents", "projects");
    this.projectsLoading = false;
    if (outcome.kind === "done") {
      this.projects = parseProjects(outcome.value);
      this.projectsError = undefined;
    } else {
      this.projectsError = outcome.message;
      this.showToast(outcome.message, true);
    }
    this.changed();
  }

  /** Reads the providers' models and efforts a new agent can take; a request still out is not repeated. */
  async refreshLaunchOptions(this: AppStore): Promise<void> {
    // A second caller waits for the request already out.
    if (this.launchOptionsPending) return this.launchOptionsPending;
    this.launchOptionsPending = (async () => {
      const outcome = await this.call("agents", "options");
      // Without them, new agents start on their providers' defaults.
      if (outcome.kind === "done") this.launchOptions = parseLaunchOptions(outcome.value);
      this.launchOptionsPending = undefined;
      this.changed();
    })();
    return this.launchOptionsPending;
  }

  /** Rereads the overview; asked again while a read is out, it reads once more after it, and both callers wait for that. */
  refreshOverview(this: AppStore): Promise<void> {
    if (this.overviewRead) {
      this.overviewStale = true;
      return this.overviewRead;
    }
    this.overviewRead = (async () => {
      do {
        this.overviewStale = false;
        this.overviewAt = Date.now();
        const outcome = await this.call("agents", "overview");
        if (outcome.kind === "done") {
          const overview = parseOverview(outcome.value);
          if (overview) {
            this.overview = overview;
            this.overviewJson = JSON.stringify(outcome.value);
            const live = [...overview.attention, ...overview.running, ...overview.ready];
            this.settleStarting(live.map((agent) => ({ key: agent.conversation_key || agent.id, state: agent.state })));
          }
          this.overviewError = overview ? undefined : "The server sent an overview this client cannot read";
        } else {
          this.overviewError = outcome.message;
        }
        this.changed();
      } while (this.overviewStale);
      this.overviewRead = undefined;
    })();
    return this.overviewRead;
  }

  /** The lists' project colours are the overview's: they read it at most once a minute unless the overview shows and reads it. */
  readColors(this: AppStore): void {
    if (this.link.kind !== "online" || this.overviewRead || Date.now() - this.overviewAt < 60_000) return;
    void this.refreshOverview();
  }

  /** Gives a project, live or not, another of the 12 colors, shown at once, then rereads the overview. */
  async setProjectColor(this: AppStore, project: string, color: number, person?: string): Promise<boolean> {
    if (this.overview) {
      this.overview = { ...this.overview, colors: recolored(this.overview.colors ?? [], project, color, person) };
      this.changed();
    }
    const outcome = await this.call("agents", "canvas_color", { project, color, ...(person ? { person } : {}) }, 20);
    if (outcome.kind !== "done") this.showToast(outcome.kind === "uncertain" ? `${outcome.message} The color may have changed.` : outcome.message, true);
    await this.refreshOverview();
    return outcome.kind === "done";
  }

  async refreshHistory(this: AppStore): Promise<void> {
    this.historyLoading = true;
    this.changed();
    const outcome = await this.call("agents", "history");
    this.historyLoading = false;
    if (outcome.kind === "done") {
      this.history = parseHistory(outcome.value);
      this.historyError = undefined;
      this.settleStarting(this.history.map((entry) => ({ key: resumeKey(entry), state: entry.state })));
    } else {
      this.historyError = outcome.message;
    }
    this.changed();
  }

  /**
   * Ends what reads as starting once the server answers for it: resumes whose
   * chat or reported conversation is live, and launches whose chat appeared.
   */
  settleStarting(this: AppStore, reported: { key: string; state: Wire.TopicState }[] = []): boolean {
    const resuming = stillResuming(this.resuming, this.state.topics, reported);
    const { pending: launches, claims } = claimLaunches(this.launches, this.state);
    if (resuming === this.resuming && launches === this.launches) return false;
    this.resuming = resuming;
    this.launches = launches;
    // An agent started here opens once its chat appears, unless the owner went to another chat.
    const opened = launchedChat(claims);
    if (opened) this.show({ kind: "topic", topic: opened });
    return true;
  }

  /**
   * Starts a new agent in a project's Agents window. Launches are never retried.
   * A manager also takes `members`, chats to put in its team, and `task`, the
   * owner's request; Muxscope answers once it has its brief, which can take
   * minutes, so its row shows starting from the start.
   */
  async createAgent(this: AppStore, args: { project: string; cwd: string; provider?: string; model?: string; effort?: string; manager?: boolean; members?: string[]; task?: string; team?: Record<string, Wire.LaunchChoice>; group?: string; prompt?: string; ephemeral?: boolean; attachments?: Outgoing[]; voice?: VoiceNote }): Promise<RequestOutcome> {
    if (args.manager) return createManager(this, args);
    const payload: Record<string, unknown> = { project: args.project, cwd: args.cwd };
    // Deleted once idle for the server's time, as the owner asked for this chat.
    if (args.ephemeral) payload.ephemeral = true;
    // A project another person shares is named by its group: it starts in their machine.
    if (args.group) payload.group = args.group;
    if (args.provider) payload.provider = args.provider;
    if (args.model) payload.model = args.model;
    if (args.effort) payload.effort = args.effort;
    // Its first message: the worker sends it once the agent takes input, and answers after.
    const prompt = args.prompt?.trim();
    // Photos and files, or a voice note alone, go with the first message: Muxscope sends them in its chat once it takes input.
    // A voice note goes alone.
    const files: Outgoing[] = args.voice ? [{ kind: "voice", mime: args.voice.mime, data: args.voice.data, fileName: args.voice.fileName, duration: args.voice.duration }] : (args.attachments ?? []);
    if (files.some(uploaded)) {
      // Videos and large files upload first; the request names them, and they go once it replied.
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
    const caption = args.voice ? undefined : prompt;
    if (caption || files.length) {
      const outcome = await createPrompted(this, { ...args, prompt: caption }, payload);
      if (outcome.kind !== "uncertain") for (const f of files) if (f.upload) this.videoUploads.cancel(f.upload);
      return outcome;
    }
    const known = Object.keys(this.state.topics);
    const from = this.openChat;
    const outcome = await this.call("agents", "create", payload, 60);
    if (outcome.kind === "done") {
      // Its row shows starting until its chat appears.
      const launch: Launch = { id: crypto.randomUUID(), project: args.project, provider: args.provider, since: Date.now(), known, from };
      this.launches = [...this.launches, ...launchesSeeing([launch], this.openChat)];
      this.settleStarting();
      setTimeout(() => this.settleStarting() && this.changed(), LAUNCH_WAIT);
      this.showToast(`Starting an agent in ${args.project}`);
    } else if (outcome.kind === "failed") this.showToast(outcome.message, true);
    else this.showToast(`${outcome.message} The agent may have started; check the list before trying again.`, true);
    return outcome;
  }

  /** Adds the agent behind `manager` to the chats' managers, which Muxscope tells; they keep the others. Never retried. */
  async assignAgents(this: AppStore, manager: string, members: string[]): Promise<RequestOutcome> {
    const outcome = await this.call("agents", "assign", { manager, members }, 60);
    const name = displayName(this.state, manager);
    if (outcome.kind === "done") {
      const value = obj(outcome.value);
      const joined = Array.isArray(value.members) ? value.members.length : members.length;
      const done = `Added ${count(joined, "agent")} to ${name}`;
      if (value.notified === false) this.showWarning(`${done}, but ${name} was not told: ${str(value.notice_error) ?? "the notice was refused"}.`);
      else this.showToast(done);
    } else if (outcome.kind === "failed") this.showToast(outcome.message, true);
    else this.showToast(`${outcome.message} The team may have changed; check the list before trying again.`, true);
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
   * Takes chats out of `manager`'s team, or without it out of every team, and
   * dissolves the teams of managers among them in none; their managers are told.
   * Never retried.
   */
  async releaseAgents(this: AppStore, topics: string[], manager?: string): Promise<RequestOutcome> {
    const outcome = await this.call("agents", "release", { topics, ...(manager ? { manager } : {}) }, 60);
    if (outcome.kind === "done") {
      const value = obj(outcome.value);
      const dismissed = Array.isArray(value.dismissed) ? value.dismissed.length : 0;
      if (value.notified === false) this.showWarning(`Done, but a manager was not told: ${str(value.notice_error) ?? "it did not take the message"}`);
      else this.showToast(manager ? `Removed from ${displayName(this.state, manager)}'s team` : dismissed ? "Stopped managing" : "Removed from every team");
    } else if (outcome.kind === "failed") this.showToast(outcome.message, true);
    else this.showToast(`${outcome.message} The team may have changed; check the list before trying again.`, true);
    return outcome;
  }

  /**
   * Sets a chat's managers to exactly these chats, `[]` for none; each manager
   * added or removed is told. A link that would make an agent its own manager is
   * refused, changing nothing: the outcome says why. Never retried.
   */
  async setManagers(this: AppStore, topic: string, managers: string[]): Promise<RequestOutcome> {
    const outcome = await this.call("agents", "managers", { topic, managers }, 60);
    if (outcome.kind === "done") {
      const value = obj(outcome.value);
      if (value.notified === false) this.showWarning(`Managers changed, but a manager was not told: ${str(value.notice_error) ?? "it did not take the message"}`);
      else this.showToast(managers.length === 0 ? "No managers" : managers.length === 1 ? `Managed by ${displayName(this.state, managers[0])}` : `${managers.length} managers`);
    } else if (outcome.kind === "uncertain") this.showToast(`${outcome.message} Its managers may have changed; check before trying again.`, true);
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
   *  topic event brings it. True once Muxscope took it; a failure is a toast. */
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
    const name = this.state.topics[topic]?.master ? "Master" : displayName(this.state, topic);
    if (outcome.kind === "done") this.showToast(`${muted ? "Muted" : "Unmuted"} ${name}`);
    else if (outcome.kind === "failed") this.showToast(outcome.message, true);
    else this.showToast(`${outcome.message} It may have changed; the chat shows which.`, true);
    this.changed();
    return outcome;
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
    const name = "topic" in target ? (this.state.topics[target.topic]?.master ? "Master" : displayName(this.state, target.topic)) : target.title;
    if (outcome.kind === "done") this.showToast(kept ? `Keeping ${name}` : `No longer keeping ${name}`);
    else if (outcome.kind === "failed") this.showToast(outcome.message, true);
    else this.showToast(`${outcome.message} It may have changed; ${"topic" in target ? "the chat" : "History"} shows which.`, true);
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
    const after = Math.round((this.launchOptions?.ephemeral_after_ms ?? 30 * 60_000) / 60_000);
    if (outcome.kind === "done") this.showToast(ephemeral ? `${name} deletes after ${after} min idle` : `${name} is no longer ephemeral`);
    else if (outcome.kind === "failed") this.showToast(outcome.message, true);
    else this.showToast(`${outcome.message} It may have changed; ${"topic" in target ? "the chat" : "History"} shows which.`, true);
    this.changed();
    if (this.history && outcome.kind !== "failed") void this.refreshHistory();
    return outcome;
  }

  /** Ends a chat's agent with the core's guarded shutdown: nothing is typed to it
   *  or added to the chat, whose topic event then shows it exited. Never resent. */
  async stopAgent(this: AppStore, topic: string): Promise<RequestOutcome> {
    this.stopping = new Set(this.stopping).add(topic);
    this.changed();
    // Muxscope answers once the agent has exited.
    const outcome = await this.call("agents", "stop", { topic }, 60);
    const stopping = new Set(this.stopping);
    stopping.delete(topic);
    this.stopping = stopping;
    if (outcome.kind === "failed") this.showToast(outcome.message, true);
    else if (outcome.kind === "uncertain") this.showToast(`${outcome.message} The agent may have stopped; check its chat before trying again.`, true);
    this.changed();
    return outcome;
  }

  /** Ends the turn a chat's agent is working on, as Escape does in its terminal; the
   *  agent keeps running, and its topic event then shows it ready. Nothing is added
   *  to the chat. Never resent. */
  async interruptAgent(this: AppStore, topic: string): Promise<RequestOutcome> {
    this.interrupting = new Set(this.interrupting).add(topic);
    this.changed();
    const outcome = await this.call("agents", "interrupt", { topic }, 30);
    const interrupting = new Set(this.interrupting);
    interrupting.delete(topic);
    this.interrupting = interrupting;
    if (outcome.kind === "failed") this.showToast(outcome.message, true);
    else if (outcome.kind === "uncertain") this.showToast(`${outcome.message} The turn may have ended; check its chat before trying again.`, true);
    else {
      const last = this.state.messages[topic]?.at(-1);
      if (last) this.interrupted = new Map(this.interrupted).set(topic, last.id);
    }
    this.changed();
    return outcome;
  }

  /** Resumes an exited conversation from history. Launches are never retried. */
  async resumeAgent(this: AppStore, entry: HistoryEntry): Promise<RequestOutcome> {
    // It reads as starting from now on, here and in its chat.
    const key = resumeKey(entry);
    this.resuming = new Map(this.resuming).set(key, { key, topic: entry.topic, since: Date.now() });
    this.changed();
    setTimeout(() => this.settleStarting() && this.changed(), RESUME_WAIT);
    const outcome = await this.call("agents", "resume", { id: entry.id }, 60);
    if (outcome.kind === "failed" && this.resuming.has(key)) {
      const resuming = new Map(this.resuming);
      resuming.delete(key);
      this.resuming = resuming;
    }
    if (outcome.kind === "done") {
      this.showToast(`Resuming ${entry.title || "the conversation"}`);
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
    } else if (outcome.kind === "failed") this.showToast(outcome.message, true);
    else this.showToast(`${outcome.message} It may be resuming; check the list before trying again.`, true);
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
    let deleted = 0;
    let firstError: string | undefined;
    for (const target of targets) {
      const outcome = await this.call("agents", "delete", target.topic ? { topic: target.topic } : { conversation_key: target.conversationKey }, 60);
      const rest = new Set(this.deleting);
      rest.delete(keyOf(target));
      this.deleting = rest;
      if (outcome.kind === "done") {
        deleted++;
        const key = str(obj(outcome.value).conversation_key) ?? target.conversationKey;
        // Its entry goes now; its app chat goes with the server's topic_deleted.
        this.history = this.history?.filter((e) => !(key && e.conversationKey === key) && !(target.topic && e.topic === target.topic));
      } else firstError ??= outcome.kind === "failed" ? outcome.message : `${outcome.message} It may have been deleted; check the list before trying again.`;
      this.changed();
    }
    if (targets.length === 1) {
      if (firstError) this.showToast(firstError, true);
      else this.showToast(`Deleted ${targets[0].title}`);
    } else if (firstError) this.showToast(`Deleted ${deleted} of ${targets.length}; ${firstError}`, true);
    else this.showToast(`Deleted ${targets.length} chats`);
    this.refreshHistory();
    if (this.overview) this.refreshOverview();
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
  else if (outcome.kind === "failed" && changedRefusal(outcome.message)) store.showToast("The file changed since it was shown. Look at it again.", true);
  else if (outcome.kind === "failed") store.showToast(outcome.message, true);
  else store.showToast(`${outcome.message} It may have changed; the project shows which.`, true);
  store.changed();
  if (outcome.kind !== "done") void store.refreshProjectFiles();
  return outcome;
}

/** An agent with its first message: it shows as starting at once, since the worker answers once the message went in, up to about half a minute later. */
async function createPrompted(store: AppStore, args: { project: string; provider?: string; prompt?: string }, payload: Record<string, unknown>): Promise<RequestOutcome> {
  const since = Date.now();
  const launch: Launch = { id: crypto.randomUUID(), project: args.project, provider: args.provider, since, known: Object.keys(store.state.topics), until: since + MANAGER_TIMEOUT * 1000, from: store.openChat };
  store.launches = [...store.launches, launch];
  store.changed();
  const outcome = await store.call("agents", "create", args.prompt ? { ...payload, prompt: args.prompt } : payload, MANAGER_TIMEOUT);
  // Refused: nothing started. Otherwise its row waits a while longer for its chat.
  const until = Date.now() + LAUNCH_WAIT;
  store.launches = outcome.kind === "failed" ? store.launches.filter((l) => l.id !== launch.id) : store.launches.map((l) => (l.id === launch.id ? { ...l, until } : l));
  store.settleStarting();
  setTimeout(() => store.settleStarting() && store.changed(), LAUNCH_WAIT);
  if (outcome.kind === "done") {
    const receipt = obj(outcome.value);
    // Started either way; a message that did not go in is said, never sent again.
    if (receipt.prompted === false) store.showWarning(`The agent started in ${args.project}, but its first message wasn’t sent: ${typeof receipt.prompt_error === "string" ? receipt.prompt_error : "it did not take it"}. Write it in its chat.`);
    else store.showToast(`Started an agent in ${args.project}`);
  } else if (outcome.kind === "failed") store.showToast(outcome.message, true);
  else store.showToast(`${outcome.message} The agent may have started; check the list before trying again.`, true);
  store.changed();
  return outcome;
}

async function createManager(store: AppStore, args: { project: string; cwd: string; provider?: string; model?: string; effort?: string; members?: string[]; task?: string; team?: Record<string, Wire.LaunchChoice>; ephemeral?: boolean; group?: string }): Promise<RequestOutcome> {
  const payload: Record<string, unknown> = { project: args.project, cwd: args.cwd, manager: true };
  if (args.ephemeral) payload.ephemeral = true;
  if (args.provider) payload.provider = args.provider;
  if (args.model) payload.model = args.model;
  if (args.effort) payload.effort = args.effort;
  if (args.members?.length) payload.members = args.members;
  if (args.team && Object.keys(args.team).length) payload.team = args.team;
  const task = args.task?.trim();
  if (task) payload.task = task;
  const since = Date.now();
  const launch: Launch = { id: crypto.randomUUID(), project: args.project, provider: args.provider, since, known: Object.keys(store.state.topics), manager: true, until: since + MANAGER_TIMEOUT * 1000, from: store.openChat };
  store.launches = [...store.launches, launch];
  store.changed();
  const outcome = await store.call("agents", "create", payload, MANAGER_TIMEOUT);
  // Refused: nothing started. Otherwise its row waits a while longer for its chat.
  const until = Date.now() + LAUNCH_WAIT;
  store.launches = outcome.kind === "failed" ? store.launches.filter((l) => l.id !== launch.id) : store.launches.map((l) => (l.id === launch.id ? { ...l, until } : l));
  store.settleStarting();
  setTimeout(() => store.settleStarting() && store.changed(), LAUNCH_WAIT);
  if (outcome.kind === "done") {
    const value = obj(outcome.value);
    if (value.briefed === false) store.showWarning(`The manager in ${args.project} started without its brief: ${str(value.brief_error) ?? "it did not take it"}. Tell it what to do in its chat.`);
    else store.showToast(`Started a manager in ${args.project}`);
  } else if (outcome.kind === "failed") store.showToast(outcome.message, true);
  else store.showToast(`${outcome.message} The manager may have started; check the list before trying again.`, true);
  store.changed();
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
