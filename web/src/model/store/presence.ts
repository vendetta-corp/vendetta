// Reading markers, pagination, foreground/idle presence, badges, notifications, alerts, web push, and toasts.
import type { AgentToast } from "../../kit/agentToasts";
import { type AlertSound } from "../../kit/alerts";
import * as chat from "../../kit/chatState";
import { displayName } from "../../kit/chatState";
import { MAC, boundLetters } from "../../kit/keymap";
import type * as Wire from "../../kit/wire";
import { type Message, notifies, sourceLabel, unreachableWorker } from "../../kit/models";
import * as webPush from "../push";
import { here, pushPlace, pushesFor, pushesFromHere } from "../servers";
import { readLocal, writeLocal } from "../storage";
import { closeMedia } from "../viewer";
import type { AppStore } from "../store";
import { ALERT_NOTICE_MS, type AlertNotice, MESSAGE_NOTICE_MS, type Toast, nextToastId, pagesOpen } from "./types";

/** What Mark as read would mark, by state: menus and buttons ask on every render. */
const unreadFor = new WeakMap<chat.ChatState, Map<string, boolean>>();
const unreadChatsOf = new WeakMap<chat.ChatState, number>();

/** What the server that pushes was last told of this browser's subscription. */
interface PushTold {
  server: string;
  endpoint?: string;
  at: number;
}

const PUSH_TOLD_MS = 24 * 60 * 60 * 1000;

export class PresenceSlice {
  /** The chat in the message log an app's chat is drawn from; none for one drawn from its messages. */
  logOf(this: AppStore, topic?: string): Wire.ChatInLog | undefined {
    return topic ? this.state.topics[topic]?.log : undefined;
  }

  /** Vendetta holds older messages of the chat than this browser does. */
  hasOlder(this: AppStore, topic?: string): boolean {
    const log = this.logOf(topic);
    if (log) return this.log.hasOlder(log.worker, log.chat);
    return chat.hasOlder(this.state, topic);
  }

  /** The chat's older messages are on their way. */
  loadingOlder(this: AppStore, topic?: string): boolean {
    const log = this.logOf(topic);
    if (log) return this.log.loadingOlder(log.worker, log.chat);
    return chat.loadingOlder(this.state, topic);
  }

  /** The chat's older messages could not be read, and are asked for again only by the reader. */
  olderRefused(this: AppStore, topic?: string): boolean {
    const log = this.logOf(topic);
    return !!log && this.log.olderRefused(log.worker, log.chat);
  }

  /** Asks for the chat's messages before the oldest held, as the owner scrolls up to it; nothing while some are on their way. */
  loadOlder(this: AppStore, topic?: string) {
    const log = this.logOf(topic);
    if (log) return this.log.loadOlder(log.worker, log.chat);
    const [next, effects] = chat.loadOlder(this.state, topic);
    this.state = next;
    for (const effect of effects) if (effect.type === "older") this.askOlder(effect.topic, effect.before);
    this.changed();
  }

  /** Its `older_result` answers on this connection; a new one asks again for a gap. */
  askOlder(this: AppStore, topic: string | undefined, before: string) {
    this.sendFrame({ type: "older", request: `older-${Math.random().toString(36).slice(2, 10)}`, topic: topic ?? null, before, limit: 50 });
  }

  markRead(this: AppStore, topic?: string) {
    const before = this.state;
    const [next, mark] = chat.markAllRead(before, topic);
    // Without a mark too: the engine may report what the drawing of a chat changed.
    if (next === before) return;
    this.state = next;
    if (mark) this.sendFrame({ type: "read", topic: topic ?? null, ...mark });
    this.updateBadge();
    this.scheduleSave();
    this.changed();
  }

  /** Whether Mark as read for these would mark anything. */
  hasUnread(this: AppStore, targets: { chats?: string[]; projects?: string[] }): boolean {
    const key = `${targets.chats?.join("\n") ?? ""}\t${targets.projects?.join("\n") ?? ""}`;
    let known = unreadFor.get(this.state);
    if (!known) unreadFor.set(this.state, (known = new Map()));
    let has = known.get(key);
    if (has === undefined) {
      has = chat.markable(this.state, chat.readCovers(this.state, targets.chats, targets.projects)).length > 0;
      known.set(key, has);
    }
    return has;
  }

  /**
   * Mark as read for chats, managers, projects, or a selection: every chat
   * they cover, each once, in one `read`. The toast says how many had
   * anything unread; returns that.
   */
  markReadAll(this: AppStore, targets: { chats?: string[]; projects?: string[] }): number {
    return this.markReadCovering(chat.readCovers(this.state, targets.chats, targets.projects));
  }

  /** How many chats (plus notices, if unread) have anything unread: what Mark all as read would mark. */
  unreadChats(this: AppStore): number {
    let count = unreadChatsOf.get(this.state);
    if (count === undefined) {
      const rootUnread = chat.notices(this.state).items.some((item) => item.unread) ? 1 : 0;
      unreadChatsOf.set(this.state, (count = chat.markable(this.state).length + rootUnread));
    }
    return count;
  }

  /** Mark all as read: every chat with anything unread, teams, shared chats, and notices included. */
  markAllRead(this: AppStore): number {
    return this.markReadCovering(chat.readAll(this.state), true);
  }

  markReadCovering(this: AppStore, topics: string[], includeRoot = false): number {
    const reads: ({ topic: string | null } & chat.ReadMark)[] = [];
    let markedRoot = false;
    const before = this.state;
    let state = before;
    for (const topic of topics) {
      const [next, mark] = chat.markAllRead(state, topic, true);
      state = next;
      if (mark) reads.push({ topic, ...mark });
    }
    if (includeRoot) {
      const [next, mark] = chat.markAllRead(state, undefined, true);
      state = next;
      if (mark) {
        markedRoot = true;
        reads.push({ topic: null, ...mark });
      }
    }
    if (state !== before) {
      this.state = state;
      if (reads.length) this.sendFrame({ type: "read", reads });
      this.updateBadge();
      this.scheduleSave();
      this.changed();
    }
    this.showToast(
      reads.length === 0
        ? "Nothing unread"
        : reads.length === 1 && markedRoot
          ? "Marked notices as read"
          : reads.length === 1
            ? "Marked 1 chat as read"
            : `Marked ${reads.length} chats as read`,
    );
    return reads.length;
  }

  computeForeground(this: AppStore): boolean {
    return document.visibilityState === "visible" && document.hasFocus() && !this.idle;
  }

  noteActivity(this: AppStore) {
    this.idle = false;
    if (this.isActiveWindow()) {
      this.resetIdleTimer();
      this.setForeground(true);
    }
  }

  resetIdleTimer(this: AppStore) {
    clearTimeout(this.idleTimer);
    this.idleTimer = setTimeout(() => {
      this.idle = true;
      this.setForeground(false);
    }, 120_000);
  }

  isActiveWindow(this: AppStore): boolean {
    return document.visibilityState === "visible" && document.hasFocus();
  }

  syncForegroundTimers(this: AppStore, active: boolean) {
    clearTimeout(this.idleTimer);
    clearInterval(this.presenceTimer);
    this.idleTimer = undefined;
    this.presenceTimer = undefined;
    if (!active) return;
    this.resetIdleTimer();
    this.presenceTimer = setInterval(() => this.sendPresence(), 60_000);
  }

  setForeground(this: AppStore, value: boolean) {
    if (value === this.foreground) return;
    this.foreground = value;
    this.syncForegroundTimers(value);
    this.sendPresence();
    if (value) {
      this.reconnectNow();
      if (this.route.kind === "topic") this.markRead(this.route.topic);
      else if (this.route.kind === "notices") this.markRead(undefined);
    } else this.flush();
  }

  /** The letters this device's keys bind, which the worker keeps plugin pages' letters clear of. */
  sendKeys(this: AppStore) {
    this.sendFrame({ type: "ui_keys", taken: [...boundLetters(this.shortcuts, MAC)].sort() });
  }

  sendPresence(this: AppStore) {
    const frame: Record<string, unknown> = { type: "presence", foreground: this.foreground };
    const topic = this.presenceTopic();
    if (topic !== undefined) frame.topic = topic;
    this.sendFrame(frame);
  }

  /** Asks for a logged chat's reply as it is written while it is shown and this tab is visible. */
  showLiveText(this: AppStore, topic: string): () => void {
    this.liveTextTopic = topic;
    this.syncLiveText();
    return () => {
      if (this.liveTextTopic !== topic) return;
      this.liveTextTopic = undefined;
      this.syncLiveText();
    };
  }

  /** Sends `live_text` when which logged chat this visible tab shows changed on this connection. */
  syncLiveText(this: AppStore) {
    const topic = this.isOnline && document.visibilityState !== "hidden" && this.liveTextTopic && this.logOf(this.liveTextTopic) ? this.liveTextTopic : undefined;
    if (topic === this.liveTextSent) return;
    const frame = chat.liveTextFrame(this.state, topic);
    if (!frame) return;
    if (this.sendFrame(frame)) this.liveTextSent = topic;
  }

  /** The chat presence names; null, the root chat, and none, a screen of chats, hold back every push. */
  presenceTopic(this: AppStore): string | null | undefined {
    if (this.route.kind === "topic") return this.route.topic ?? null;
    if (this.route.kind === "notices") return null;
    if (this.route.kind === "command") return this.command?.lookingAt ?? this.masterTopic ?? null;
    return undefined;
  }

  updateBadge(this: AppStore) {
    const count = chat.totalUnread(this.state);
    document.title = count ? `(${count}) Vendetta` : "Vendetta";
    // The icon counts for the server whose pushes this browser takes.
    if (!this.pushEnabled && pushPlace()) return;
    const nav = navigator as Navigator & { setAppBadge?: (n: number) => Promise<void>; clearAppBadge?: () => Promise<void> };
    if (count) nav.setAppBadge?.(count).catch(() => {});
    else nav.clearAppBadge?.().catch(() => {});
  }

  async enableNotifications(this: AppStore): Promise<NotificationPermission | "unsupported"> {
    if (!("Notification" in window)) return "unsupported";
    const permission = Notification.permission === "default" ? await Notification.requestPermission() : Notification.permission;
    this.notificationsEnabled = permission === "granted";
    writeLocal("notifications", this.notificationsEnabled);
    this.changed();
    return permission;
  }

  disableNotifications(this: AppStore) {
    this.notificationsEnabled = false;
    writeLocal("notifications", false);
    this.changed();
  }

  notify(this: AppStore, message: Message) {
    if (!this.notificationsEnabled && !this.pushEnabled) return;
    // A muted chat notifies no one; its alerts still sound, as `alert` does.
    if (message.topic && (!this.state.topics[message.topic] || this.state.topics[message.topic].muted)) return;
    // A turn's in-between responses notify no one, as the server's pushes do not: only its end does.
    if (!notifies(message)) return;
    const body = chat.preview(this.state, message);
    const title = message.topic && this.state.topics[message.topic]?.master ? "Master" : displayName(this.state, message.topic);
    // In front, it shows in the page, as the iPhone app shows a push for another chat; over the
    // root chat or a screen of chats, where the server pushes nothing, the screen shows it.
    if (this.foreground) {
      if (this.presenceTopic()) this.noticeAlert({ id: nextToastId(), message, chat: title, text: body || "New message" });
      return;
    }
    // In the background the server's push shows it.
    if (this.pushEnabled) return;
    if (!this.notificationsEnabled || !("Notification" in window) || Notification.permission !== "granted") return;
    const n = new Notification(title, { body: body || "New message", tag: `vendetta-${message.topic ?? "root"}` });
    n.onclick = () => {
      window.focus();
      if (message.topic) this.show({ kind: "topic", topic: message.topic });
      else this.show({ kind: "notices", focus: message.id });
      n.close();
    };
  }

  /** An agent's alert as it falls due: its sound, and a notification while this tab is hidden. */
  alert(this: AppStore, message: Message, sound: AlertSound) {
    if (this.alertSounds) this.alerts.play(sound);
    if (message.topic && !this.state.topics[message.topic]) return;
    // A root-chat alert says what sounded it, "From bambu-watch-p1p"; an agent's names its chat.
    const source = message.topic ? undefined : sourceLabel(message);
    const title = source ?? (message.topic && this.state.topics[message.topic]?.master ? "Master" : displayName(this.state, message.topic));
    // In the background the server's push shows it.
    if (this.pushEnabled && !this.foreground) return;
    if (document.visibilityState === "hidden" && "Notification" in window && Notification.permission === "granted") {
      const n = new Notification(title, { body: message.text || "Alert", tag: `vendetta-alert-${message.id}`, requireInteraction: sound === "alarm" });
      n.onclick = () => {
        window.focus();
        if (message.topic) this.show({ kind: "topic", topic: message.topic });
        else this.show({ kind: "notices", focus: message.id });
        n.close();
      };
    } else if (!this.isViewing(message.topic) || pagesOpen().length) this.noticeAlert({ id: nextToastId(), message, chat: title, ...(source ? { source: true } : {}), sound });
  }

  noticeAlert(this: AppStore, notice: AlertNotice) {
    this.alertNotice = notice;
    this.changed();
    setTimeout(() => this.dismissAlertNotice(notice.id), notice.sound ? ALERT_NOTICE_MS : MESSAGE_NOTICE_MS);
  }

  /** Takes the alert banner away: that one, or whichever shows. */
  dismissAlertNotice(this: AppStore, id?: number) {
    if (!this.alertNotice || (id !== undefined && this.alertNotice.id !== id)) return;
    this.alertNotice = undefined;
    this.changed();
  }

  /** Opens the alert's chat, closing a page or the media viewer that shows over it first. */
  openAlertNotice(this: AppStore) {
    const notice = this.alertNotice;
    if (!notice) return;
    for (const page of pagesOpen()) page.dispatchEvent(new Event("cancel", { cancelable: true }));
    closeMedia();
    this.alertNotice = undefined;
    if (notice.message.topic) this.show({ kind: "topic", topic: notice.message.topic });
    else this.show({ kind: "notices", focus: notice.message.id });
  }

  /** Turns Web Push on: the browser's permission, a subscription with the server's key, and the server told. */
  async enablePush(this: AppStore): Promise<void> {
    this.pushProblem = webPush.unsupported();
    if (this.pushProblem) return this.changed();
    const permission = Notification.permission === "default" ? await Notification.requestPermission() : Notification.permission;
    if (permission !== "granted") {
      this.pushProblem = permission === "denied" ? "Blocked in the browser's site settings." : "Notifications were not allowed.";
      return this.changed();
    }
    this.pushEnabled = true;
    writeLocal("webPush", pushesFor()?.key ?? true);
    await this.syncPush();
  }

  async disablePush(this: AppStore): Promise<void> {
    const from = pushesFromHere() ? undefined : pushPlace();
    this.pushEnabled = false;
    this.pushProblem = undefined;
    writeLocal("webPush", false);
    writeLocal("pushTold", null);
    if (!from) this.sendFrame({ type: "web_push_unsubscribe" });
    // One that is off learns it from the push service, as the subscription ends here.
    else void webPush.tell(from.url, from.pairing.token, false).catch(() => {});
    this.changed();
    await webPush.unsubscribe().catch(() => {});
  }

  /** Names this browser's subscription to the server that pushes, whichever server the page is on. */
  async syncPush(this: AppStore): Promise<void> {
    if (!pushesFromHere()) return this.syncPushElsewhere();
    if (!this.pushEnabled) return;
    const key = this.state.webPushKey;
    if (!key) {
      // Said only once the server has: an older snapshot may lack it.
      if (this.link.kind === "online") this.pushProblem = "The server has Web Push turned off.";
      return this.changed();
    }
    if (webPush.unsupported() || Notification.permission !== "granted") {
      this.pushProblem = webPush.unsupported() ?? (Notification.permission === "denied" ? "Blocked in the browser's site settings." : undefined);
      return this.changed();
    }
    try {
      const subscription = await webPush.subscribe(key);
      if (!this.pushEnabled || key !== this.state.webPushKey) return;
      if (this.sendFrame({ type: "web_push_subscribe", key, subscription })) writeLocal("pushTold", { server: here, endpoint: subscription.endpoint, at: Date.now() } satisfies PushTold);
      this.pushProblem = undefined;
    } catch {
      this.pushProblem = "The browser's push service could not be reached. It is tried again on the next connection.";
    }
    this.changed();
  }

  /**
   * On another server than the pushes come from, that one is told over a connection of its own, which
   * touches nothing of this page's: when the subscription changed, and once a day.
   */
  async syncPushElsewhere(this: AppStore): Promise<void> {
    const from = pushPlace();
    if (!from) return;
    const say = (problem?: string) => {
      if (this.pushEnabled) this.pushProblem = problem;
      this.changed();
    };
    if (webPush.unsupported() || Notification.permission !== "granted") {
      return say(webPush.unsupported() ?? (Notification.permission === "denied" ? "Blocked in the browser's site settings." : undefined));
    }
    const told = readLocal<PushTold | null>("pushTold", null);
    const known = told?.server === from.key && told.endpoint === (await webPush.endpoint().catch(() => undefined));
    if (known && Date.now() - told.at < PUSH_TOLD_MS) return;
    try {
      const { endpoint, why } = await webPush.tell(from.url, from.pairing.token, true);
      if (pushPlace()?.key !== from.key) return;
      if (endpoint) writeLocal("pushTold", { server: from.key, endpoint, at: Date.now() } satisfies PushTold);
      say(why && `${from.name}: ${why}`);
    } catch {
      // What it was told before still holds.
      say(known ? undefined : `${from.name} could not be reached to turn them on. It is tried again on the next connection.`);
    }
  }

  /** Whether this page, in front, shows a push for `target` itself, so the browser need not. */
  showsPush(this: AppStore, target: webPush.PushTarget): boolean {
    if (!this.isOnline || this.leaving) return false;
    if (pushesFromHere()) return true;
    const from = pushPlace();
    if (!from || !this.sameFleet(from) || !target.fleetKey) return false;
    const found = chat.pushOpen(this.state, target.topic, target.fleetKey);
    const topic = found !== "wait" && found.topic ? this.state.topics[found.topic] : undefined;
    return !!topic && !unreachableWorker(topic, this.endpoints);
  }

  setAlertSounds(this: AppStore, value: boolean) {
    this.alertSounds = value;
    writeLocal("alertSounds", value);
    this.changed();
  }

  /** Asks the browser to allow notifications, which alerts use while this tab is hidden. */
  async allowNotifications(this: AppStore): Promise<NotificationPermission | "unsupported"> {
    if (!("Notification" in window)) return "unsupported";
    const permission = Notification.permission === "default" ? await Notification.requestPermission() : Notification.permission;
    this.changed();
    return permission;
  }

  showToast(this: AppStore, text: string, error = false) {
    this.showSaid({ text, tone: error ? "error" : "done", stays: false });
  }

  /** Something that worked, but not wholly, such as a manager that did not get its brief; it stays longer. */
  showWarning(this: AppStore, text: string) {
    this.showSaid({ text, tone: "warning", stays: true });
  }

  /** A toast in the kit's words, tone and time. */
  showSaid(this: AppStore, { text, tone, stays }: AgentToast) {
    this.toastFor({ id: nextToastId(), text, error: tone === "error", ...(tone === "warning" && { warning: true }) }, stays ? 9000 : 2800);
  }

  toastFor(this: AppStore, toast: Toast, ms: number) {
    this.toast = toast;
    this.changed();
    setTimeout(() => {
      if (this.toast?.id === toast.id) {
        this.toast = undefined;
        this.changed();
      }
    }, ms);
  }

  dismissToast(this: AppStore) {
    this.toast = undefined;
    this.changed();
  }
}
