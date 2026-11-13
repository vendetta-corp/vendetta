// People, shares, jobs, instances, container projects, providers, and the Claude login.

import * as chat from "../../kit/chatState";
import { obj, str } from "../../kit/models";
import { type LaunchPlace, launchPlace } from "../../kit/launch";
import { type Shares, type EndedShare, endedShares, endedText, type ContainerProject, type Job, type Pairing, type RemovalPlan, parseClaudeLogin, parseContainerProjects, parseInstances, parseMachinesShared, parseJobs, parsePairing, parsePeople, parsePlan, parseShares } from "../../kit/sharing";
import { parseProviders } from "../../kit/providers";
import type { AppStore, RequestOutcome } from "../store";

export class SharingSlice {
  // MARK: People, shares, and container projects

  /**
   * One sharing or people request. A refusal says why and changed nothing; an
   * uncertain one is never sent again, and says to look before trying. `busy`
   * names what it acts on, so its button waits.
   */
  /** `inline`: the caller shows a refusal where it was asked, so it is not toasted too. */
  async sharing(this: AppStore, kind: "people" | "projects" | "shares", action: string, args: Record<string, unknown> | undefined, busy: string, success?: string, timeout = 45, inline = false): Promise<RequestOutcome> {
    this.sharingBusy = new Set(this.sharingBusy).add(busy);
    this.changed();
    const outcome = await this.call(kind, action, args, timeout);
    const left = new Set(this.sharingBusy);
    left.delete(busy);
    this.sharingBusy = left;
    if (outcome.kind === "done") {
      if (success) this.showToast(success);
      trackJob(this, outcome.value);
    } else if (outcome.kind === "failed") {
      // `not_git` is a question for the person, asked where they started it.
      if (outcome.reason !== "not_git" && !inline) this.showToast(outcome.message, true);
    } else {
      this.showToast(`${outcome.message} It may or may not have happened; look before trying again.`, true);
    }
    this.changed();
    return outcome;
  }

  /** The job a request started, by the id its value names. */
  jobOf(this: AppStore, value: unknown): Job | undefined {
    const job = obj(value).job;
    const id = typeof job === "string" ? job : str(obj(job).id);
    return id ? this.state.jobs?.find((j) => j.id === id) : undefined;
  }

  async refreshPeople(this: AppStore): Promise<void> {
    const outcome = await this.call("people", "list", undefined, 20);
    if (outcome.kind !== "done") return;
    this.state = chat.withLists(this.state, { people: parsePeople(outcome.value) });
    this.changed();
  }

  /** Jobs as they are now: `jobs` events missed while away are not replayed. */
  async refreshJobs(this: AppStore): Promise<void> {
    const before = this.state.jobs;
    const outcome = await this.call("jobs", "list", undefined, 20);
    // A jobs event or a started job since it was asked for is newer than this reply.
    if (outcome.kind !== "done" || this.state.jobs !== before) return;
    this.state = chat.withLists(this.state, { jobs: parseJobs(outcome.value) });
    this.changed();
  }

  async refreshShares(this: AppStore): Promise<void> {
    const asked = this.sharesEvents;
    const outcome = await this.call("shares", "list", undefined, 20);
    // A shares event since it was asked for is newer than this reply.
    if (outcome.kind !== "done" || this.sharesEvents !== asked) return;
    const before = this.state.shares;
    this.state = chat.withLists(this.state, { shares: parseShares(outcome.value) });
    this.sharesChanged(before);
    this.changed();
  }

  endedRecently(this: AppStore): { by: string }[] {
    const now = Date.now();
    this.ended = this.ended.filter((e) => now - e.at < 15_000);
    return this.ended;
  }

  /** Says which received shares went since `before`, unless this person left them. */
  sharesChanged(this: AppStore, before: Shares | undefined) {
    // Only a list that was read before can tell what went.
    if (before) announceEnded(this, endedShares(before.received, this.state.shares?.received ?? [], this.leaving));
  }

  async refreshInstances(this: AppStore): Promise<void> {
    const outcome = await this.call("people", "instances", undefined, 30);
    if (outcome.kind === "done") {
      this.instances = parseInstances(outcome.value);
      this.machinesShared = parseMachinesShared(outcome.value);
      this.instancesError = undefined;
    } else {
      this.instancesError = outcome.message;
    }
    this.changed();
  }

  async refreshContainers(this: AppStore, instance?: string): Promise<void> {
    const outcome = await this.call("projects", "list", instance ? { instance } : undefined, 30);
    if (outcome.kind === "done") {
      this.containers = { ...this.containers, [instance ?? ""]: parseContainerProjects(outcome.value) };
      this.containersError = undefined;
    } else {
      this.containersError = outcome.message;
    }
    this.changed();
  }

  /** This person's own container project of that name, as last listed. */
  container(this: AppStore, project: string, instance?: string): ContainerProject | undefined {
    return this.containers[instance ?? ""]?.find((p) => p.name === project);
  }

  /** Where an agent in `project` starts, for saying so: its machine, the project (an app-only person), or the computer's Agents window. */
  launchPlace(this: AppStore, project: string): LaunchPlace {
    const container = !!this.container(project) || Object.values(this.state.groups).some((g) => g.name === project && !!g.machine);
    return launchPlace(this.state.admin, container);
  }

  // MARK: Providers

  /** What this person can connect or is given; `providers` events keep it current after. */
  async refreshProviders(this: AppStore): Promise<void> {
    this.providersAsked = true;
    const before = this.state.providers;
    this.providersError = undefined;
    this.changed();
    const outcome = await this.call("providers", "list", undefined, 20);
    if (outcome.kind !== "done") {
      if (!this.state.providers) this.providersError = outcome.message;
      this.changed();
      return;
    }
    // An event since it was asked for is newer than this reply.
    if (this.state.providers !== before) return;
    const parsed = parseProviders(outcome.value);
    if (!parsed) {
      if (!this.state.providers) this.providersError = "Muxscope sent a list this app cannot read.";
      this.changed();
      return;
    }
    this.state = chat.withLists(this.state, { providers: parsed.providers });
    this.changed();
  }

  /**
   * One provider call, never resent. The caller shows a refusal where it was
   * asked; the provider's new state arrives as a `providers` event.
   */
  async providerCall(this: AppStore, provider: string, action: string, args?: Record<string, unknown>): Promise<RequestOutcome> {
    const busy = `${provider}:${action}`;
    this.providerBusy = new Set(this.providerBusy).add(busy);
    this.changed();
    const outcome = await this.call("providers", "call", { provider, action, ...(args ? { args } : {}) }, action === "list" ? 35 : 15);
    const left = new Set(this.providerBusy);
    left.delete(busy);
    this.providerBusy = left;
    this.changed();
    return outcome;
  }

  async refreshClaudeLogin(this: AppStore): Promise<void> {
    const outcome = await this.request({ type: "claude_login" }, 20);
    if (outcome.kind === "done") {
      this.claudeLogin = parseClaudeLogin(outcome.value);
      this.claudeLoginError = this.claudeLogin ? undefined : "Muxscope sent a status this app cannot read.";
    } else {
      this.claudeLoginError = outcome.message;
    }
    this.changed();
  }

  /** A person's new pairing code, to hand over. */
  async pairPerson(this: AppStore, name: string): Promise<Pairing | undefined> {
    const outcome = await this.sharing("people", "pair", { name }, `pair:${name}`);
    return outcome.kind === "done" ? parsePairing(outcome.value) : undefined;
  }

  /** A removal's plan, shown before anything goes. */
  async removalPlan(this: AppStore, kind: "people" | "projects", args: Record<string, unknown>, busy: string): Promise<RemovalPlan | undefined> {
    const outcome = await this.sharing(kind, "remove_plan", args, busy);
    if (outcome.kind !== "done") return undefined;
    const plan = parsePlan(outcome.value);
    if (!plan) this.showToast("Muxscope sent a plan this app cannot read. Nothing was removed.", true);
    return plan;
  }

  /** A share change; the lists are reread after, whatever happened. */
  async changeShare(this: AppStore, action: "share" | "set_role" | "unshare" | "leave", args: Record<string, unknown>, success?: string): Promise<RequestOutcome> {
    if (action === "leave") {
      // Leaving is this person's own doing: no "stopped sharing" toast for it, from here or from Muxscope.
      this.leaving.add(String(args.id));
      const by = this.state.shares?.received.find((r) => r.id === args.id)?.by;
      if (by) this.ended.push({ by, at: Date.now() });
    }
    const outcome = await this.sharing("shares", action, args, `share:${action}:${String(args.id ?? args.topic ?? args.project ?? "")}`, success);
    void this.refreshShares();
    return outcome;
  }
}

/** A started job's first state, until its `jobs` events arrive. */
function trackJob(store: AppStore, value: unknown) {
  const job = obj(value).job;
  if (!job || typeof job !== "object") return;
  const [parsed] = parseJobs({ jobs: [job] });
  if (!parsed) return;
  const others = (store.state.jobs ?? []).filter((j) => j.id !== parsed.id);
  store.state = chat.withLists(store.state, { jobs: [parsed, ...others] });
}

function announceEnded(store: AppStore, list: EndedShare[]) {
  for (const e of list) {
    store.ended.push({ by: e.by, at: Date.now() });
    store.showToast(endedText(e));
  }
}
