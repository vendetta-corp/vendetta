// Navigation: routes, deep links, push targets, endpoint carry-switch, sidebar focus, and view projection.
import * as chat from "../../kit/chatState";
import { type CarryTopic } from "../../kit/connect";
import { type Ref, type Reference, parseReference, withoutReferenceLink } from "../../kit/references";
import { readable } from "../../kit/serverLink";
import { chatVisit, projectVisit, withVisit } from "../../kit/switcher";
import { above, managersOf } from "../../kit/teams";
import type { LinkedChat, RunKind } from "../../kit/wire";
import { workerIcon } from "../../kit/workers";
import * as webPush from "../push";
import { writeHere } from "../storage";
import { here, pushPlace } from "../servers";
import { testMs } from "../words";
import { sectionsNow } from "../sections";
import type { AppStore } from "../store";
import { REQUESTS, type Route, nextFocusId, pageCovered, parseRoute, routePath } from "./types";

/** The addresses the shown screen was opened from, nearest first: kept with its entry in the browser's history, so
 * going back or a reload brings them again, and a visit by any other road has none. */
export function wayBack(): readonly string[] {
  const kept = history.state as { at?: string; from?: string[] } | null;
  return kept?.at === location.hash ? (kept.from ?? []) : [];
}

function goTo(path: string, inPlace: boolean, from: readonly string[]) {
  if (inPlace) location.replace(path);
  else location.hash = path;
  history.replaceState(from.length ? { at: location.hash, from } : null, "");
}

export class NavigationSlice {
  /** An address that can't be read, as of a link cut short: says so, and stays where it was. */
  brokenLink(this: AppStore): boolean {
    if (readable(location.hash)) return false;
    history.replaceState(null, "", "#/" + routePath(this.route));
    this.showToast("This link is broken: part of its address is missing", true);
    return true;
  }

  /** `#/conversation/<hash>[/reply/<anchor>]`, as ntfy alerts name a conversation: opens its chat. */
  conversationLink(this: AppStore): boolean {
    const match = /^#\/conversation\/([0-9a-fA-F]{32})(?:\/reply\/([0-9a-fA-F]{16}))?$/.exec(location.hash);
    if (!match || !this.hasCredentials) return false;
    history.replaceState(null, "", "#/" + routePath(this.route));
    this.openConversation(match[1].toLowerCase(), match[2]?.toLowerCase());
    return true;
  }

  /** `#/push/<topic>[/<fleet key>]`, the page the service worker opens for a clicked push: opens its chat. */
  pushLink(this: AppStore): boolean {
    const target = webPush.parsePushLink(location.hash);
    if (!target || !this.hasCredentials) return false;
    this.route = parseRoute("#/" + routePath(this.route));
    history.replaceState(null, "", "#/" + routePath(this.route));
    this.openPush(target);
    return true;
  }

  /**
   * Opens a clicked push's chat, by its fleet key first, since the push may come from another
   * endpoint of the fleet. A chat not listed yet, as when the page has just loaded, opens once
   * it is, within 30 s, unless the owner went elsewhere meanwhile. On another server than the
   * push's, the page goes to that one if the chat is not listed soon: no choice of the owner's.
   */
  openPush(this: AppStore, target: webPush.PushTarget) {
    const from = pushPlace();
    const visit = () => void this.moveTo(from, { hash: webPush.pushLink(target), visit: "notification" });
    // A server of another coordinator knows neither the chat nor its key.
    if (from && !this.sameFleet(from)) return visit();
    this.pendingPush = undefined;
    const resolved = chat.pushOpen(this.state, target.topic, target.fleetKey);
    if (resolved !== "wait") return this.show({ kind: "topic", topic: resolved.topic });
    const pending = { target, from: location.hash };
    this.pendingPush = pending;
    setTimeout(() => {
      if (this.pendingPush !== pending) return;
      this.pendingPush = undefined;
      if (location.hash !== pending.from) return;
      if (from && from.key !== here) return visit();
      this.showToast(this.isOnline ? "That chat is no longer in Vendetta" : "Couldn't reach Vendetta to open that chat", true);
    }, from && from.key !== here ? testMs("PUSH_VISIT", 8000) : testMs("PUSH_WAIT", 30_000));
  }

  /** A waiting push's chat is listed now. */
  openPendingPush(this: AppStore) {
    const pending = this.pendingPush;
    if (!pending) return;
    const resolved = chat.pushOpen(this.state, pending.target.topic, pending.target.fleetKey);
    if (resolved === "wait") return;
    this.pendingPush = undefined;
    if (location.hash === pending.from) this.show({ kind: "topic", topic: resolved.topic });
  }

  /** The `?conversation=…&reply=…` the page was opened with; the address loses it at once. */
  openLinkedReference(this: AppStore) {
    const reference = this.referenceLink;
    if (!reference || !this.hasCredentials) return;
    this.referenceLink = undefined;
    history.replaceState(history.state, "", withoutReferenceLink(location.href));
    void this.openReferenced(reference);
  }

  /** A `vendetta://conversation/…` link a message holds: the chat its `refs` give, else as `openReferenced`. */
  openReference(this: AppStore, link: string, refs?: Ref[]) {
    const reference = parseReference(link);
    if (reference) void this.openReferenced(reference, chat.referenceTopic(this.state, reference.hash, refs));
  }

  /** Opens the chat a reference names, at its reply when it names one: `topic` when the tapped message named it, else one held here, else the one the server finds. */
  async openReferenced(this: AppStore, reference: Reference, topic?: string) {
    const known = topic ?? chat.referenceTopic(this.state, reference.hash);
    if (known) return this.focusChat(known, reference.anchor);
    await this.openConversation(reference.hash, reference.anchor);
  }

  /** Opens a chat at one of its replies, or at its end. */
  focusChat(this: AppStore, topic: string, anchor?: string) {
    this.focus = { token: nextFocusId(), topic, anchor };
    this.changed();
    this.show({ kind: "topic", topic });
  }

  /** The chat took what a reference asked it to show. */
  consumeFocus(this: AppStore, token: number) {
    if (this.focus?.token !== token) return;
    this.focus = undefined;
  }

  /** The message of a chat a reply's anchor names. */
  findReply(this: AppStore, topic: string, anchor: string): string | undefined {
    return chat.referenceReply(this.state, topic, anchor);
  }

  /** Opens the chat of a conversation by its hash; one this client knows no chat by, as in a link written before links read the same everywhere, the server finds. */
  async openConversation(this: AppStore, hash: string, anchor?: string) {
    // A tap may come before the connection is back: a request no answer came to is asked again; an answer, a refusal too, ends it.
    const deadline = Date.now() + 30_000;
    let named: number | undefined;
    while (Date.now() < deadline) {
      const held = chat.referenceTopic(this.state, hash);
      if (held) return this.focusChat(held, anchor);
      if (this.isOnline) {
        const outcome = await this.call("agents", "conversation", { hash }, 8);
        if (outcome.kind === "done") {
          const { topic, reason } = outcome.value as LinkedChat;
          if (!topic) return this.showToast(reason ?? "Vendetta can't find that conversation", true);
          if (this.state.topics[topic]) return this.focusChat(topic, anchor);
          // Its `topic` event may be on its way; a chat this client is never told of can't open here.
          named ??= Date.now();
          if (Date.now() - named >= 5_000) return this.showToast("Vendetta can't find that conversation", true);
        } else if (outcome.kind === "failed" && outcome.message !== REQUESTS.offline) return this.showToast(outcome.message, true);
      }
      await new Promise((r) => setTimeout(r, 500));
    }
    this.showToast("Couldn't reach Vendetta to open that conversation", true);
  }

  /** `#/voice` talks to Master from wherever you are; `#/voice/<topic>` opens that chat to talk there. */
  voiceLink(this: AppStore): boolean {
    const match = /^#\/voice(?:\/(.+))?$/.exec(location.hash);
    if (!match || !this.hasCredentials) return false;
    const topic = match[1] ? decodeURIComponent(match[1]) : undefined;
    // This talk takes the line's place, open or not yet.
    if (this.route.kind === "command") {
      this.closeLine();
      this.route = this.backFromCommand();
    }
    history.replaceState(null, "", topic ? `#/topic/${encodeURIComponent(topic)}` : location.pathname + location.search + (this.route.kind === "home" ? "#/" : "#/" + routePath(this.route)));
    if (topic) this.route = { kind: "topic", topic };
    this.syncOverride();
    this.noteVisit();
    this.ask({ topic });
    return true;
  }

  /**
   * Asks for a voice link's talk, or for command mode. What listens now ends at once: what is said next is meant for
   * another. The new one starts once the server has said what it offers and the page is in sight: a page loading, a tab
   * opened behind others, or a page beneath a dialog listens to nothing. Not within 30 s, it starts no more, as the
   * owner no longer expects to be heard.
   */
  ask(this: AppStore, what: { topic?: string; command?: true }) {
    this.endVoiceMode();
    // A dialog says nothing as it closes: looked at again meanwhile.
    this.asked = { ...what, until: Date.now() + 30_000, looking: setInterval(() => this.startAsked(), 200) };
    this.startAsked();
    this.changed();
  }

  /** Starts what was asked for, if it can start now, or gives it up once its time is over. */
  startAsked(this: AppStore) {
    const asked = this.asked;
    if (!asked) return;
    const seen = document.visibilityState === "visible";
    // Too late, which a tab behind others, or suspended, may hear late too: the Command screen, with no line to come, closes.
    if (Date.now() > asked.until) {
      if (asked.command) this.leaveCommand();
      else this.forgetAsked();
      if (seen && !this.isOnline) this.showToast("Couldn't reach Vendetta to start listening", true);
      return;
    }
    if (!seen || !this.isOnline || !this.state.epoch || pageCovered()) return;
    if (asked.command) {
      // Not on the way out, before the address change is heard.
      if (parseRoute(location.hash).kind === "command") this.openLine();
      return;
    }
    this.forgetAsked();
    const { topic } = asked;
    // Its chat is not here, or was left meanwhile.
    if (topic !== undefined && !(this.route.kind === "topic" && this.route.topic === topic && this.state.topics[topic])) return;
    this.startVoiceMode(topic ?? this.masterTopic);
  }

  /** What was asked for starts no more: it did, or the owner started or ended something themselves. */
  forgetAsked(this: AppStore) {
    clearInterval(this.asked?.looking);
    this.asked = undefined;
  }

  /** Remembers that the chat or project page on screen was shown now, for the jump dialog. */
  noteVisit(this: AppStore) {
    const key = this.route.kind === "topic" && this.route.topic ? chatVisit(this.route.topic) : this.route.kind === "project" ? projectVisit(this.route.project) : undefined;
    if (!key) return;
    this.visits = withVisit(this.visits, key, Date.now());
    writeHere("visits", this.visits);
  }

  /** The chats, from another screen: the one last open here, as the list beside it was left; on a narrow window the list alone. */
  showInbox(this: AppStore) {
    if (window.innerWidth < 900) return this.show({ kind: "home" });
    if (this.route.kind === "topic") return;
    const last = Object.entries(this.visits)
      .filter(([key]) => key.startsWith(chatVisit("")) && this.state.topics[key.slice(chatVisit("").length)])
      .sort((a, b) => b[1] - a[1])[0]?.[0]
      .slice(chatVisit("").length);
    const topic = last ?? this.masterTopic;
    this.show(topic ? { kind: "topic", topic } : { kind: "home" });
  }

  /** Home, from the rail or a key: on a narrow window, where the start is the chat list, a screen of its own. */
  showOverview(this: AppStore) {
    this.show({ kind: window.innerWidth < 900 ? "overview" : "home" });
  }

  /** Opens a chat from the Cmd+K palette, unfolding its project/team and marking it for top-aligned scroll. */
  openFromSwitcher(this: AppStore, topic: string) {
    this.reveal(topic);
    this.jumped = { topic, seq: ++this.jumpSeq };
    this.show({ kind: "topic", topic });
    this.changed();
  }

  /** Unfolds the chat list where it lists a chat: its projects, every team above it, and the section that holds it. */
  reveal(this: AppStore, topic: string) {
    if (!this.state.topics[topic]) return;
    const listing = new Set(chat.tree(this.view, "", true, { once: true }).sections.filter((s) => s.topics.some((t) => t.id === topic)).map((s) => s.id));
    this.unfold(listing, new Set(above(this.state, topic)));
    const section = sectionsNow(this.listBy, this.view).sections.sections.find((s) => s.kind !== "project" && s.rows.some((r) => r.topic === topic));
    if (section && this.sectionFolds[section.kind]) this.unfoldSection(section.kind);
  }

  /** Unfolds a project in the chat list: each of its sections, folded by their group. */
  revealProject(this: AppStore, project: string) {
    this.unfold(new Set(chat.tree(this.view, "", true, { once: true }).sections.filter((s) => s.title === project).map((s) => s.id)), new Set());
  }

  /** Opens `projects` in the list. Following the screen, that is lifting the owner's fold of them; the manual folds are left as they were. */
  unfold(this: AppStore, projects: ReadonlySet<string>, managers: ReadonlySet<string>) {
    let changed = false;
    if (this.followProjects) {
      const held = this.projectOverride.open;
      if ([...projects].some((id) => id in held)) {
        const open = Object.fromEntries(Object.entries(held).filter(([id]) => !projects.has(id)));
        this.projectOverride = { focus: this.projectOverride.focus, open };
        changed = true;
      }
    } else {
      const collapsed = this.collapsedProjects.filter((p) => !projects.has(p));
      if (collapsed.length !== this.collapsedProjects.length) {
        writeHere("collapsedProjects", (this.collapsedProjects = collapsed));
        changed = true;
      }
    }
    const folded = this.foldedTeams.filter((m) => !managers.has(m));
    if (folded.length !== this.foldedTeams.length) {
      writeHere("foldedTeams", (this.foldedTeams = folded));
      changed = true;
    }
    if (changed) this.changed();
  }

  /** The sections the screen puts first: those listing the chat on screen, or the project page's. None at home and elsewhere. */
  projectFocus(this: AppStore): { ids: ReadonlySet<string>; key: string } {
    const route = this.route;
    const topic = route.kind === "topic" ? route.topic : undefined;
    const project = route.kind === "project" ? route.project : undefined;
    const view = this.view;
    const memo = this.focusMemo;
    if (memo && memo.view === view && memo.topic === topic && memo.project === project) return memo.focus;
    const ids = new Set(
      !topic && !project ? [] : chat.tree(view, "", true, { once: true }).sections.filter((s) => (topic ? s.topics.some((t) => t.id === topic) : s.title === project)).map((s) => s.id),
    );
    const focus = { ids, key: [...ids].sort().join("|") };
    this.focusMemo = { view, topic, project, focus };
    return focus;
  }

  /** Whether the list shows a project's section folded: by the screen's focus and the owner's hand on it, or by the manual folds when not following. */
  projectFolded(this: AppStore, section: string): boolean {
    if (!this.followProjects) return this.collapsedProjects.includes(section);
    const { ids, key } = this.projectFocus();
    const held = this.projectOverride.focus === key ? this.projectOverride.open[section] : undefined;
    return held === undefined ? !ids.has(section) : !held;
  }

  /** The hand fold of a project ends once the screen's focus moves on, wherever the list is. */
  syncOverride(this: AppStore) {
    // Nothing to end unless the owner folded or opened a project by hand: no tree is built per event otherwise.
    if (!Object.keys(this.projectOverride.open).length || this.projectOverride.focus === this.projectFocus().key) return;
    this.projectOverride = { focus: "", open: {} };
  }

  /** The icon worker `id` is drawn with: the owner's pick, else its OS's. */
  workerIconOf(this: AppStore, id: string): string {
    return workerIcon(this.workerList.find((worker) => worker.id === id));
  }

  /** The icon a chat's place draws for worker `id` in its name's place: the owner's pick, else its OS's;
   *  none for a worker the workers list lacks, whose name shows instead. */
  listedWorkerIconOf(this: AppStore, id: string): string | undefined {
    const listed = this.workerList.find((worker) => worker.id === id);
    return listed ? workerIcon(listed) : undefined;
  }

  /** The kind of run worker `id` is; none for any other computer. */
  runOf(this: AppStore, id: string | undefined): RunKind | undefined {
    return id ? this.workerList.find((worker) => worker.id === id)?.run : undefined;
  }

  /** A worker's name as a person reads it: never its id, which a server names a worker by when it has no name for it yet. */
  workerNameOf(this: AppStore, worker: { id: string; name: string } | undefined): string | undefined {
    if (!worker) return undefined;
    if (worker.name && worker.name !== worker.id) return worker.name;
    return this.workerList.find((listed) => listed.id === worker.id)?.name ?? "another host";
  }

  /** Who a chat works under, by its first manager's name; the Master manages everyone, so it goes unsaid. */
  managerNameOf(this: AppStore, topic: string): string | undefined {
    const first = managersOf(this.state, topic).find((id) => !this.state.topics[id].master);
    return first ? this.state.topics[first].title : undefined;
  }

  carryTopics(this: AppStore): CarryTopic[] {
    return Object.values(this.state.topics).map((topic) => ({ id: topic.id, fleet_key: topic.fleetKey }));
  }

  /** Whether chat `topic` is open and waits for the new endpoint to name it. */
  carrying(this: AppStore, topic: string | undefined): boolean {
    return this.route.kind === "topic" && this.route.topic === topic && (this.switching || this.carryWaiting.has(topic ?? ""));
  }

  /** Moves the open chat and the drafts to the new endpoint's chats of the same conversations.
   *  A just-started endpoint may name a chat only after its snapshot: it stays open, its draft
   *  kept, until a later change names it, and closes after the kit's `carryWaitMs`. */
  carry(this: AppStore, moves: string | undefined) {
    if (!moves) return;
    const { opens, waiting, drafts } = JSON.parse(moves) as { opens: Record<string, string | null>; waiting: string[]; drafts: Record<string, string> };
    this.carryWaiting = new Set(waiting);
    if (JSON.stringify(drafts) !== JSON.stringify(this.drafts)) {
      this.drafts = drafts;
      writeHere("drafts", drafts);
    }
    const open = this.route.kind === "topic" ? this.route.topic : undefined;
    if (open && open in opens && opens[open] !== open) this.show(opens[open] ? { kind: "topic", topic: opens[open] } : { kind: "home" }, true);
    this.changed();
  }

  /** The wait for chats the new endpoint did not name ran out: those still unnamed close. */
  carryGiveUp(this: AppStore) {
    const gone = this.carrySwitch.giveUp().filter((id) => !this.state.topics[id]);
    this.carryWaiting = new Set();
    if (this.route.kind === "topic" && this.route.topic !== undefined && gone.includes(this.route.topic)) this.show({ kind: "home" }, true);
    this.changed();
  }

  /** The address that changed, as the screen shown. */
  followHash(this: AppStore) {
    if (this.brokenLink() || this.voiceLink() || this.conversationLink() || this.pushLink() || this.serverLink()) return;
    const before = this.route;
    this.route = parseRoute(location.hash);
    this.cameFrom = wayBack();
    this.syncOverride();
    // Ending the line goes back to where the owner was.
    if (this.route.kind === "command" && before.kind !== "command") this.commandFrom = before;
    if (this.route.kind === "command") this.enterCommand();
    else if (this.command || this.asked?.command) this.leaveCommand();
    // A reference's reply is shown only by the chat it opened.
    if (this.focus && !(this.route.kind === "topic" && this.route.topic === this.focus.topic)) this.focus = undefined;
    this.sendPresence();
    if (this.route.kind === "topic") this.markRead(this.route.topic);
    this.noteVisit();
    this.changed();
  }

  /**
   * Takes up an address changed since the screen was drawn, before its `hashchange`, which a
   * browser may run after a key pressed meanwhile: whether it did. The key then acts on the
   * screen the address names.
   */
  catchUpRoute(this: AppStore): boolean {
    if (routePath(parseRoute(location.hash)) === routePath(this.route)) return false;
    this.caughtUp = location.hash;
    this.followHash();
    return true;
  }

  /**
   * Opens an app page; `inPlace` puts it in the shown page's place in the browser's history, as a picker's choice does.
   * With `fromHere` its way back leads to the shown one, as from a page in the viewer always.
   */
  show(this: AppStore, route: Route, inPlace = false, fromHere = route.kind === "page_view") {
    if (route.kind === "topic" && route.topic && !this.state.topics[route.topic]) return;
    const path = "#/" + routePath(route);
    if (location.hash === path) return;
    // One that led here is gone back to, so ways back never go round.
    const way = [location.hash || "#/", ...this.cameFrom];
    goTo(path, inPlace, inPlace ? this.cameFrom : fromHere ? way.slice(way.indexOf(path) + 1) : []);
  }

  /** Back to the screen the shown one was opened from, which keeps its own way back. */
  goBack(this: AppStore) {
    const [to, ...from] = this.cameFrom;
    if (to) goTo(to, false, from);
  }

  /** The chat state as shown: chats of conversations being resumed read as starting. */
  get view(): chat.ChatState {
    const self = this as unknown as AppStore;
    if (self.shown?.state !== self.state || self.shown.resuming !== self.resuming || self.shown.moves !== self.moves) {
      const topics = [...self.resuming.values()].flatMap((r) => (r.topic ? [r.topic] : []));
      const view = chat.starting(self.state, topics);
      const list = self.moves.reduce((l, move) => move(l), self.state.list);
      self.shown = { state: self.state, resuming: self.resuming, moves: self.moves, view: list === view.list ? view : chat.viewing(view, { list }) };
    }
    return self.shown.view;
  }

  get viewingTopic(): string | undefined | null {
    const self = this as unknown as AppStore;
    return self.route.kind === "topic" ? self.route.topic : null;
  }

  /** The chat on screen: a topic, "" for the root chat, or undefined on any other screen. */
  get openChat(): string | undefined {
    const self = this as unknown as AppStore;
    return self.route.kind === "topic" ? (self.route.topic ?? "") : undefined;
  }

  setPageViewChat(this: AppStore, topic: string | undefined) {
    this.pageViewChat = topic;
  }

  isViewing(this: AppStore, topic?: string): boolean {
    if (!this.foreground) return false;
    if (this.route.kind === "command") return !!topic && (topic === this.masterTopic || topic === this.command?.lookingAt);
    if (this.route.kind === "page_view") return !!topic && topic === this.pageViewChat;
    return this.route.kind === "topic" && this.route.topic === topic;
  }
}
