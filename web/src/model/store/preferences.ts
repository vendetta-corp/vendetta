// Terminal inspection, keyboard shortcuts, local preferences, drafts, pins, and agent reordering.
import * as chat from "../../kit/chatState";
import { draftAfter } from "../../kit/forward";
import { type BindingId, MAC, rebind } from "../../kit/keymap";
import type { SectionKind } from "../../kit/lists";
import { fromWire } from "../../kit/models";
import * as kit from "../../kit/rust";
import { placeholderId } from "../../kit/projectFiles";
import { type PinChange, withPin } from "../../kit/support";
import { toggleFold } from "../../kit/teams";
import type * as Wire from "../../kit/wire";
import { draftAttachments, draftAttachmentsLabel, writeEntryHere, writeHere, writeLocal } from "../storage";
import type { AppStore } from "../store";
import {
  type ChatMode,
  type Inspection,
  type InspectorView,
  type ListMove,
  type Outgoing,
  type ProgressReply,
  type RowSize,
  TERMINAL_PREFIX,
  applyAccent,
  nextInspectionId,
} from "./types";

export class PreferencesSlice {
  // MARK: Inspection

  /** Reads the agent's terminal, its reply shown beside or over the chat; the kit keeps both out of the chat. */
  inspect(this: AppStore, topic?: string) {
    const request: Inspection = { token: nextInspectionId(), topic, clientId: crypto.randomUUID() };
    this.inspection = request;
    this.changed();
    const sent = this.sendFrame({ type: "send", client_id: request.clientId, topic: topic ?? null, text: "/read" });
    if (!sent) {
      this.inspectionFailed(request.token, "Offline");
      return;
    }
    setTimeout(() => this.inspectionFailed(request.token, "No reply from Vendetta"), 15_000);
  }

  closeInspection(this: AppStore) {
    this.inspection = undefined;
    if (this.inspectorView === "terminal") this.inspectorView = undefined;
    writeLocal("inspectorView", this.inspectorView ?? null);
    this.changed();
  }

  /** Sets one action's keys, or with none puts back its defaults; remembered. */
  setShortcut(this: AppStore, id: BindingId, keys: string[] | undefined) {
    this.shortcuts = rebind(this.shortcuts, id, keys, MAC);
    writeLocal("shortcuts", Object.keys(this.shortcuts).length ? this.shortcuts : null);
    this.sendKeys();
    this.changed();
  }

  /** Every action back to its default keys. */
  resetShortcuts(this: AppStore) {
    this.shortcuts = {};
    writeLocal("shortcuts", null);
    this.sendKeys();
    this.changed();
  }

  /** Opens the chat switcher or the cheat sheet, or with nothing closes them. */
  openKeyboard(this: AppStore, which?: "switcher" | "cheatSheet") {
    this.keyboard = which;
    this.changed();
  }

  /** Opens the switcher with what was typed in the chat list's search box; it takes the text as it opens. */
  openSearch(this: AppStore, query = "") {
    this.switcherQuery = query;
    this.openKeyboard("switcher");
  }

  setRecordingShortcut(this: AppStore, on: boolean) {
    this.recordingShortcut = on;
    this.changed();
  }

  editPins(this: AppStore, open: boolean) {
    this.pinsOpen = open;
    this.changed();
  }

  setListBy(this: AppStore, value: "state" | "project") {
    if (this.listBy === value) return;
    this.listBy = value;
    writeLocal("listBy", value);
    this.changed();
  }

  /** Folds a section of the list, or opens it, and keeps it so. */
  foldSection(this: AppStore, kind: SectionKind, folded: boolean) {
    this.sectionFolds = { ...this.sectionFolds, [kind]: folded };
    writeLocal("sectionFolds", this.sectionFolds);
    this.changed();
  }

  /** Lifts the owner's fold of a section: it is open or folded as the kit gives it. */
  unfoldSection(this: AppStore, kind: SectionKind) {
    const { [kind]: _, ...rest } = this.sectionFolds;
    this.sectionFolds = rest;
    writeLocal("sectionFolds", rest);
    this.changed();
  }

  /** Flips the list between By state and By project, remembered. */
  toggleListBy(this: AppStore) {
    this.setListBy(this.listBy === "state" ? "project" : "state");
  }

  setTasksCalendar(this: AppStore, value: boolean) {
    if (this.tasksCalendar === value) return;
    this.tasksCalendar = value;
    writeLocal("tasksCalendar", value);
    this.changed();
  }

  /** Shows or hides the inspector beside a chat, remembered. */
  toggleInspector(this: AppStore, open = !this.inspectorOpen) {
    this.inspectorOpen = open;
    writeLocal("inspectorOpen", open);
    this.changed();
  }

  /** The inspector's view, kept as the owner moves between chats: Terminal reads the chat shown, Team draws its hierarchy. */
  showInspectorView(this: AppStore, view: InspectorView | undefined, topic?: string) {
    this.inspectorView = view;
    this.inspectorViewIn = topic;
    writeLocal("inspectorView", view ?? null);
    if (view === "terminal") {
      if (topic) this.inspect(topic);
    } else this.inspection = undefined;
    this.changed();
  }

  inspectionFailed(this: AppStore, token: number, message: string) {
    if (this.inspection?.token !== token || this.inspection.reply) return;
    this.inspection = { ...this.inspection, failed: message };
    this.changed();
  }

  /** Captures the router's reply to a pending inspection. */
  observeInspection(this: AppStore, frame: Record<string, unknown>) {
    const request = this.inspection;
    if (!request || request.reply || request.failed) return;
    if (frame.type === "sent" && frame.client_id === request.clientId) {
      this.inspection = { ...request, command: Number(frame.id) };
    } else if (frame.type === "send_failed" && frame.client_id === request.clientId) {
      this.inspection = { ...request, failed: typeof frame.message === "string" ? frame.message : "Not sent" };
    } else if (frame.type === "message" && request.command) {
      if (!frame.message) return;
      const message = fromWire(frame.message as Wire.Message);
      if (!message || message.from !== "agent" || message.topic !== request.topic || Number(message.id) <= request.command) return;
      // Only the exact snapshot reply; anything else stays an ordinary message.
      if (!message.text.startsWith(TERMINAL_PREFIX)) return;
      this.inspection = { ...request, reply: message };
    }
  }

  // MARK: Local preferences

  isCollapsed(this: AppStore, id: string) {
    return this.collapsed.includes(id);
  }

  toggleCollapsed(this: AppStore, id: string) {
    this.collapsed = this.collapsed.includes(id) ? this.collapsed.filter((x) => x !== id) : [...this.collapsed, id].slice(-1000);
    writeHere("collapsed", this.collapsed);
    this.changed();
  }

  draft(this: AppStore, topic?: string): string {
    return this.drafts[chat.key(topic)] ?? "";
  }

  setDraft(this: AppStore, text: string, topic?: string) {
    const k = chat.key(topic);
    const value = text.trim() ? text : undefined;
    if (this.drafts[k] === value) return;
    const drafts = { ...this.drafts };
    if (value) drafts[k] = value;
    else delete drafts[k];
    this.drafts = drafts;
    writeEntryHere("drafts", k, value);
    this.changed();
  }

  /** Puts `text` after a chat's draft, and a composer showing that chat takes it at once. */
  putDraft(this: AppStore, text: string, topic?: string) {
    this.replaceDraft(draftAfter(this.draft(topic), text), topic);
  }

  /** Makes `text` a chat's draft, and a composer showing that chat takes it at once. */
  replaceDraft(this: AppStore, text: string, topic?: string) {
    this.setDraft(text, topic);
    this.draftPut = { key: chat.key(topic), n: (this.draftPut?.n ?? 0) + 1 };
    this.changed();
  }

  /** The attachments a chat's draft keeps on this device, as it left them. */
  async draftAttachments(this: AppStore, topic?: string): Promise<Outgoing[]> {
    return draftAttachments.load(chat.key(topic));
  }

  /** Keeps a chat's draft attachments on this device, or forgets them when there are none. */
  setDraftAttachments(this: AppStore, attachments: Outgoing[], topic?: string) {
    const k = chat.key(topic);
    void draftAttachments.save(k, attachments);
    const label = draftAttachmentsLabel(attachments.length);
    if (this.draftMedia[k] === label) return;
    const media = { ...this.draftMedia };
    if (label) media[k] = label;
    else delete media[k];
    this.draftMedia = media;
    writeEntryHere("draftMedia", k, label);
    this.changed();
  }

  setProjectLimit(this: AppStore, value: number) {
    this.projectLimit = value;
    writeLocal("projectLimit", value);
    this.changed();
  }

  setChatMode(this: AppStore, mode: ChatMode) {
    if (this.chatMode === mode) return;
    this.chatMode = mode;
    writeLocal("chatMode", mode);
    this.changed();
  }

  /** What the owner's settings show, as the view mode allows: Reply none, All everything. */
  get thinkingShown(): boolean {
    const self = this as unknown as AppStore;
    return self.chatMode === "all" || (self.chatMode === "normal" && self.showThinking);
  }

  get toolCallsShown(): boolean {
    const self = this as unknown as AppStore;
    return self.chatMode === "all" || (self.chatMode === "normal" && self.showToolCalls);
  }

  get liveDiffsShown(): boolean {
    const self = this as unknown as AppStore;
    return self.chatMode === "all" || (self.chatMode === "normal" && self.showLiveDiffs);
  }

  setShowThinking(this: AppStore, value: boolean) {
    this.showThinking = value;
    writeLocal("showThinking", value);
    this.changed();
  }

  setShowToolCalls(this: AppStore, value: boolean) {
    this.showToolCalls = value;
    writeLocal("showToolCalls", value);
    this.changed();
  }

  setFollowProjects(this: AppStore, value: boolean) {
    if (this.followProjects === value) return;
    this.followProjects = value;
    this.projectOverride = { focus: "", open: {} };
    writeLocal("followProjects", value);
    this.changed();
  }

  /** Opens or folds a project by hand while `focus` stays what the list is following. */
  setProjectOpen(this: AppStore, section: string, open: boolean, focus: string) {
    const held = this.projectOverride.focus === focus ? this.projectOverride.open : {};
    this.projectOverride = { focus, open: { ...held, [section]: open } };
    this.changed();
  }

  setShowLiveDiffs(this: AppStore, value: boolean) {
    if (this.showLiveDiffs === value) return;
    this.showLiveDiffs = value;
    writeLocal("showLiveDiffs", value);
    this.sendFrame(JSON.parse(kit.KitLink.liveDiffsFrame(value)));
    this.changed();
  }

  /** Replies to a Progress item from the strip or a card: the composer shows it as a replied-to message. */
  replyToProgressItem(this: AppStore, reply: ProgressReply | undefined) {
    if (this.progressReply === reply) return;
    this.progressReply = reply;
    this.changed();
  }

  /**
   * Starts or ends a row's drag. A drop target knows the dragged row at once; the list folds and
   * shrinks a moment later, once the browser has its drag image, since changing it sooner ends the drag.
   */
  setDragging(this: AppStore, topic: string | undefined) {
    if (this.dragging === topic) return;
    this.dragging = topic;
    const show = () => {
      if (this.dragging !== topic) return;
      document.documentElement.classList.toggle("is-dragging-row", !!topic);
      this.changed();
    };
    if (topic) setTimeout(show);
    else show();
  }

  /** The teams folded now: the owner's, and a dragged manager's. */
  foldsNow(this: AppStore): string[] {
    return this.dragging && !this.foldedTeams.includes(this.dragging) ? [...this.foldedTeams, this.dragging] : this.foldedTeams;
  }

  toggleTeam(this: AppStore, manager: string) {
    const known = Object.keys(this.state.topics).length > 0;
    const declared = (id: string) => id.startsWith("declared:") && (this.projectFiles?.some((f) => f.agents.some((a) => placeholderId(f, a) === id)) ?? true);
    this.foldedTeams = toggleFold(this.foldedTeams, manager, (id) => !known || !!this.state.topics[id] || declared(id));
    writeHere("foldedTeams", this.foldedTeams);
    this.changed();
  }

  /** Folds or unfolds a project's section in the chat list, by its group. */
  toggleProject(this: AppStore, section: string) {
    this.collapsedProjects = this.collapsedProjects.includes(section) ? this.collapsedProjects.filter((x) => x !== section) : [...this.collapsedProjects, section].sort();
    writeHere("collapsedProjects", this.collapsedProjects);
    this.changed();
  }

  setShortcutHints(this: AppStore, value: boolean) {
    this.shortcutHints = value;
    writeLocal("shortcutHints", value);
    this.changed();
  }

  setMatchProjects(this: AppStore, value: boolean) {
    this.matchProjects = value;
    writeLocal("matchProjects", value);
    this.changed();
  }

  setAccent(this: AppStore, choice: string, custom?: string) {
    this.accent = choice;
    if (custom) this.accentCustom = custom;
    writeLocal("accent", choice === "default" ? null : choice);
    writeLocal("accentCustom", this.accentCustom);
    applyAccent(choice, this.accentCustom);
    this.changed();
  }

  setAppearance(this: AppStore, value: "system" | "light" | "dark") {
    this.appearance = value;
    writeLocal("appearance", value === "system" ? null : value);
    if (value === "system") delete document.documentElement.dataset.mode;
    else document.documentElement.dataset.mode = value;
    this.changed();
  }

  setRowSize(this: AppStore, value: RowSize) {
    this.rowSize = value;
    writeLocal("rowSize", value === "regular" ? null : value);
    this.changed();
  }

  /** Pins or unpins the agent behind a chat, for every device: the list shows it at once, and goes back with a toast when refused. */
  pinAgent(this: AppStore, topic: string, pinned: boolean): Promise<boolean> {
    return this.changePin("agents", { topic, pinned }, { agent: topic, pinned });
  }

  /** Pins or unpins a project by name, for every device; `before` a pinned project to pin or move it in front of (its own name: the end). */
  pinProject(this: AppStore, project: string, pinned: boolean, before?: string): Promise<boolean> {
    return this.changePin("projects", { project, pinned, ...(before !== undefined ? { before } : {}) }, { project, pinned, before });
  }

  async changePin(this: AppStore, kind: "agents" | "projects", args: Record<string, unknown>, change: PinChange): Promise<boolean> {
    const prev = this.state.pinned;
    const next = withPin(prev, change);
    if (next !== prev) {
      this.state = chat.withLists(this.state, { pinned: next });
      this.changed();
    }
    const call = () => this.call(kind, "pin", args, 20);
    const agent = "agent" in change ? change.agent : undefined;
    const band: chat.Band = agent && this.state.topics[agent]?.state === "exited" ? "exited" : "live";
    const outcome = agent ? await this.moving((list) => chat.pinMoved(list, agent, change.pinned, band), call) : await call();
    if (outcome.kind === "done") return true;
    // The `pinned` event brings what the worker kept; until then, what was there before.
    if (this.state.pinned === next) {
      this.state = chat.withLists(this.state, { pinned: prev });
      this.changed();
    }
    this.showToast(outcome.message, true);
    return false;
  }

  /** Shows `move` over every list the server sends until `call` answers; by then the list it caused has come. */
  async moving<T>(this: AppStore, move: ListMove, call: () => Promise<T>): Promise<T> {
    this.moves = [...this.moves, move];
    this.changed();
    try {
      return await call();
    } finally {
      this.moves = this.moves.filter((m) => m !== move);
      this.changed();
    }
  }

  /**
   * Reorders sibling chats manually, persisted on the worker and synced to all apps. The move shows at
   * once over every list the server sends until its reply, before which the list it caused arrives; then
   * the newest list shows as given, so the row never jumps back (docs/app-protocol.md, Chat list).
   */
  async reorderAgents(this: AppStore, topics: string[]): Promise<boolean> {
    if (!topics.length) return false;
    const order = [...topics];
    const outcome = await this.moving((list) => chat.moved(list, order), () => this.call("agents", "reorder", { topics }, 20));
    if (outcome.kind !== "done") this.showToast(outcome.message, true);
    this.changed();
    return outcome.kind === "done";
  }
}
