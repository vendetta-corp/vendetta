// People, shares, jobs, instances, and container projects.

import * as chat from "../../kit/chatState";
import { obj, str } from "../../kit/models";
import { type LaunchPlace, launchPlace } from "../../kit/launch";
import { type Shares, type EndedShare, endedShares, endedText, type ContainerProject, type Job, type Pairing, type RemovalPlan, parseContainerProjects, parseInstances, parseJobs, parsePairing, parsePeople, parsePlan, parseShares } from "../../kit/sharing";
import type { NotePerson } from "../../kit/wire";
import { type Overview, type PickerKind, type SharedItem, type SourceEntry, type Target, type What, parseOverview, parseSources, targetArg } from "../../kit/people";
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

  async refreshInstances(this: AppStore): Promise<void> {
    const outcome = await this.call("people", "instances", undefined, 30);
    if (outcome.kind === "done") {
      this.instances = parseInstances(outcome.value);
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

  /** The People screens' one read: me, Everyone, each person, and my projects' sharing. */
  async refreshOverview(this: AppStore): Promise<void> {
    const asked = this.overviewAsked = (this.overviewAsked ?? 0) + 1;
    const outcome = await this.call("people", "overview", undefined, 30);
    // A newer read went out since: it answers.
    if (asked !== this.overviewAsked) return;
    if (outcome.kind === "done") {
      const parsed = parseOverview(outcome.value);
      if (parsed) {
        this.overview = parsed;
        this.overviewError = undefined;
      } else this.overviewError = "Vendetta sent a list this app cannot read.";
    } else this.overviewError = outcome.message;
    this.changed();
  }

  /**
   * Shares `what` on `to`, or stops it. The screen shows it at once; a refusal
   * puts it back, and the overview is read again either way.
   */
  async sharingSet(this: AppStore, to: Target, what: What, on: boolean, label?: string): Promise<boolean> {
    const before = this.overview;
    if (before) {
      this.overview = withShare(before, to, what, on, label);
      this.changed();
    }
    const outcome = await this.sharing("sharing", "set", { ...targetArg(to), what, on }, `set:${what}`);
    if (outcome.kind !== "done" && this.overview && before) this.overview = before;
    void this.refreshOverview();
    return outcome.kind === "done";
  }

  /** What a picker offers for a target: my skills, MCP servers, vaults, or the items a search finds. */
  async sharingSources(this: AppStore, kind: PickerKind | "item", to: Target, query?: string): Promise<SourceEntry[] | string> {
    const outcome = await this.call("sharing", "sources", { kind, ...targetArg(to), ...(query ? { query } : {}) }, 20);
    return outcome.kind === "done" ? parseSources(outcome.value) : outcome.message;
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

/** The overview with one share changed, as the screen shows it until Vendetta's answer. */
function withShare(o: Overview, to: Target, what: What, on: boolean, label?: string): Overview {
  const edit = (items: SharedItem[], from: SharedItem["from"]): SharedItem[] =>
    on ? (items.some((i) => i.what === what && i.from === from) ? items : [...items, { what, label: label ?? what, from }]) : items.filter((i) => !(i.what === what && i.from === from));
  if (to.kind === "everyone") {
    return { ...o, everyone: edit(o.everyone, "everyone"), people: o.people.map((p) => ({ ...p, sharing: edit(p.sharing, "everyone") })) };
  }
  if (to.kind === "person") return { ...o, people: o.people.map((p) => (p.name === to.person ? { ...p, sharing: edit(p.sharing, "person") } : p)) };
  return { ...o, projects: o.projects.map((p) => (p.name === to.project && p.owner === to.owner ? { ...p, sharing: edit(p.sharing, "project") } : p)) };
}
