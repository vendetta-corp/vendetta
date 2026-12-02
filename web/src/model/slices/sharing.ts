// People, shares, jobs, container projects, and what is shared.

import * as chat from "../../kit/chatState";
import { obj, str } from "../../kit/models";
import { type LaunchPlace, launchPlace } from "../../kit/launch";
import { type Shares, type EndedShare, endedShares, endedText, type ContainerProject, type Job, type RemovalPlan, parseContainerBoxes, parseContainerProjects, parseJobs, parsePeople, parsePlan, parseShares } from "../../kit/sharing";
import type { NotePerson } from "../../kit/wire";
import { type Connect, type LoginSource, type SourceEntry, type Target, parseConnect, parseOverview, parseSources } from "../../kit/people";
import type { AppStore, RequestOutcome } from "../store";

export class SharingSlice {
  // MARK: People, shares, and container projects

  /**
   * One sharing or people request. A refusal says why and changed nothing; an
   * uncertain one is never sent again, and says to look before trying. `busy`
   * names what it acts on, so its button waits.
   */
  /** `inline`: the caller shows a refusal where it was asked, so it is not toasted too. */
  async sharing(this: AppStore, kind: "people" | "projects" | "shares" | "sharing", action: string, args: Record<string, unknown> | undefined, busy: string, success?: string, timeout = 45, inline = false): Promise<RequestOutcome> {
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

  async refreshContainers(this: AppStore, instance?: string): Promise<void> {
    const outcome = await this.call("projects", "list", instance ? { person: instance } : undefined, 30);
    if (outcome.kind === "done") {
      this.containers = { ...this.containers, [instance ?? ""]: parseContainerProjects(outcome.value) };
      this.containerBoxes = { ...this.containerBoxes, [instance ?? ""]: parseContainerBoxes(outcome.value) };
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

  /** A removal's plan, shown before anything goes. */
  async removalPlan(this: AppStore, kind: "people" | "projects", args: Record<string, unknown>, busy: string): Promise<RemovalPlan | undefined> {
    const outcome = await this.sharing(kind, "remove_plan", args, busy);
    if (outcome.kind !== "done") return undefined;
    const plan = parsePlan(outcome.value);
    if (!plan) this.showToast("Vendetta sent a plan this app cannot read. Nothing was removed.", true);
    return plan;
  }

  /** A share change; the lists are reread after, whatever happened. */
  async changeShare(this: AppStore, action: "share" | "set_role" | "unshare" | "leave", args: Record<string, unknown>, success?: string): Promise<RequestOutcome> {
    if (action === "leave") {
      // Leaving is this person's own doing: no "stopped sharing" toast for it, from here or from Vendetta.
      this.leaving.add(String(args.id));
      const by = this.state.shares?.received.find((r) => r.id === args.id)?.by;
      if (by) this.ended.push({ by, at: Date.now() });
    }
    const outcome = await this.sharing("shares", action, args, `share:${action}:${String(args.id ?? args.topic ?? args.project ?? "")}`, success);
    void this.refreshShares();
    return outcome;
  }

  // MARK: People overview and sharing

  /** The People screens' one read; the app plugin also pushes it (`people_overview` frames). */
  async refreshOverview(this: AppStore): Promise<void> {
    const asked = (this.overviewAsked = (this.overviewAsked ?? 0) + 1);
    const outcome = await this.call("people", "overview", undefined, 30);
    // A newer read went out since, or a push came: that one answers.
    if (asked !== this.overviewAsked) return;
    if (outcome.kind === "done") this.takeOverview(outcome.value);
    else {
      this.overviewError = outcome.message;
      this.changed();
    }
  }

  takeOverview(this: AppStore, value: unknown): void {
    const parsed = parseOverview(value);
    if (parsed) {
      this.overview = parsed;
      this.overviewError = undefined;
    } else if (!this.overview) this.overviewError = "Vendetta sent a list this app cannot read.";
    this.overviewAsked = (this.overviewAsked ?? 0) + 1;
    this.changed();
  }

  /**
   * Shares `what` on `to`, or stops it; the pushed overview shows the outcome.
   * Claude from any source (`claude@own`) is one: off sends the item's own `what`, its row waits as Claude's.
   */
  async sharingSet(this: AppStore, to: Target, what: string, on: boolean): Promise<boolean> {
    const outcome = await this.sharing("sharing", "set", { to, what, on }, `set:${to}:${what.startsWith("claude@") ? "claude" : what}`);
    if (outcome.kind === "done") void this.refreshOverview();
    return outcome.kind === "done";
  }

  /** Where `to`'s Claude login comes from: a source, or undefined for the worker's default. */
  async sharingLogin(this: AppStore, to: Target, source: LoginSource | undefined): Promise<boolean> {
    const outcome = await this.sharing("sharing", "login", { to, login: source ?? "default" }, `login:${to}`);
    if (outcome.kind === "done") void this.refreshOverview();
    return outcome.kind === "done";
  }

  /** What a picker offers for a target: my skills, MCP servers, or vaults. */
  async sharingSources(this: AppStore, kind: "skill" | "mcp" | "vault", to: Target): Promise<SourceEntry[] | string> {
    const outcome = await this.call("sharing", "sources", { kind, to }, 20);
    return outcome.kind === "done" ? parseSources(outcome.value) : outcome.message;
  }

  /** Single items of my password manager by title; never a value. */
  async sharingSearch(this: AppStore, query: string, to: Target): Promise<SourceEntry[] | string> {
    const outcome = await this.call("sharing", "search", { query, to }, 20);
    return outcome.kind === "done" ? parseSources(outcome.value) : outcome.message;
  }

  /** A person's address, a new code, its QR, and the invite. */
  async connectPerson(this: AppStore, name: string): Promise<Connect | undefined> {
    const outcome = await this.sharing("people", "connect", { name }, `connect:${name}`);
    return outcome.kind === "done" ? parseConnect(outcome.value) : undefined;
  }

  // MARK: Notes between people

  /** Who else sees a shared chat, for its @ list: none when Vendetta refused, undefined when the reply was lost, to ask again. */
  async notePeople(this: AppStore, topic: string): Promise<NotePerson[] | undefined> {
    const outcome = await this.call("notes", "people", { topic }, 20);
    if (outcome.kind === "uncertain") return undefined;
    return outcome.kind === "done" ? parseNotePeople(obj(outcome.value).people) : [];
  }

  /** Writes a note to the chat's people; true once Vendetta took it. A refusal shows as other failed requests do. */
  async addNote(this: AppStore, topic: string, text: string, mentions: string[]): Promise<boolean> {
    const outcome = await this.call("notes", "add", { topic, text, mentions });
    if (outcome.kind === "done") return true;
    this.showToast(outcome.kind === "failed" ? outcome.message : `${outcome.message} It may or may not have been sent; look before sending it again.`, true);
    return false;
  }
}

/** A `notes people` reply's people; anything malformed is left out. */
export function parseNotePeople(value: unknown): NotePerson[] {
  if (!Array.isArray(value)) return [];
  return value.flatMap((entry): NotePerson[] => {
    const name = str(obj(entry).name);
    const display = str(obj(entry).display_name);
    return name && display ? [{ name, display_name: display }] : [];
  });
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
