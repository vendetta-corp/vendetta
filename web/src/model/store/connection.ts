// Connection lifecycle, pairing, endpoint switching, frame dispatch, and persistence flush.
import { soundFor } from "../../kit/alerts";
import * as chat from "../../kit/chatState";
import { ConnectTimers, Endpoints, type WorkerAddress } from "../../kit/connect";
import { setKnownHarnesses } from "../../kit/harnesses";
import { parseHarnesses, withHarnesses } from "../../kit/launch";
import { parseProjectFiles } from "../../kit/projectFiles";
import * as kit from "../../kit/rust";
import { historyMoved } from "../../kit/support";
import type * as Wire from "../../kit/wire";
import { answers, apart } from "../apart";
import { keptMedia } from "../kept";
import * as webPush from "../push";
import { pushesFromHere, pushesOn } from "../servers";
import { type Credentials, type LinkState, type NetworkPath, Session, pathReconnects } from "../session";
import { base64ToBlob, credentials, draftAttachments, heldSends, keptVoice, persistence, readHere, writeHere, writeLocal } from "../storage";
import { uploads as uploaded } from "../upload";
import { testMs } from "../words";
import type { AppStore } from "../store";
import { FETCH_PREFIX, type LostSend, PAGE_SEND_DROPPED, PASSED_ON, REQUESTS, UNCONFIRMED, currentPath } from "./types";

/** How long unpairing waits for the browser to end its push subscription. */
const UNSUBSCRIBE_MS = 5000;

/** The owner chooses the server on a page at an address of its own: a silent coordinator is waited for. */
const NEVER = { fallback: Number.POSITIVE_INFINITY, retry: Number.POSITIVE_INFINITY };

export class ConnectionSlice {
  /** Reads the history held again shortly, once for a burst of chat changes. */
  historySoon(this: AppStore) {
    if (this.historyChanged) return;
    this.historyChanged = setTimeout(() => {
      this.historyChanged = undefined;
      if (this.isOnline) void this.refreshHistory();
    }, 300);
  }

  start(this: AppStore) {
    const stored = credentials.load();
    if (this.session || !stored) return;
    this.device = stored.device;
    this.connect(stored.server, { kind: "token", token: stored.token });
  }

  /** Pairs with a server; false, with why, where its token could not be kept: the code stays good. */
  pair(this: AppStore, url: string, code: string, deviceName: string): boolean {
    this.pairingError = credentials.room() ? undefined : "This browser has no room to keep a pairing. Free some of its storage, then pair.";
    if (this.pairingError) {
      this.changed();
      return false;
    }
    this.session?.stop();
    this.session = undefined;
    this.server = url;
    this.connect(url, { kind: "pairing", code, deviceName });
    this.changed();
    return true;
  }

  connect(this: AppStore, url: string, creds: Credentials) {
    this.wasOnline = false;
    this.shutOut = undefined;
    this.misses = 0;
    // A coordinator's workers, kept from the last run, for when it does not answer.
    const endpoints = new Endpoints(url, apart ? NEVER : ConnectTimers);
    this.endpoints = endpoints;
    const saved = readHere<string | null>("endpoints", null);
    if (saved) endpoints.load(saved);
    this.direct = null;
    this.coordinator = endpoints.hasWorkers();
    this.pairedWorker = endpoints.pairedWorker();
    const session = new Session({
      url,
      endpoints,
      onEndpoint: (direct) => {
        writeHere("endpoints", endpoints.save());
        const coordinator = endpoints.hasWorkers();
        const paired = endpoints.pairedWorker();
        if (direct?.id === this.direct?.id && coordinator === this.coordinator && paired === this.pairedWorker) return;
        // Another endpoint: its snapshot names the same chats by other ids.
        if (direct?.id !== this.direct?.id) {
          this.carrySwitch.switched(JSON.stringify(this.carryTopics()));
          this.switching = true;
        }
        // A worker that names no `self_worker` any more left its coordinator: its fleet goes.
        if (this.pairedWorker && !paired) this.takeWorkers([]);
        this.direct = direct;
        this.coordinator = coordinator;
        this.pairedWorker = paired;
        this.changed();
      },
      // A worker linked or dropped off: its chats' rows and screens read it.
      onWorkers: (workers) => {
        if (!this.takeWorkers(workers)) return;
        this.log.refresh();
        this.changed();
      },
      credentials: creds,
      resume: () => ({ epoch: this.state.epoch, seq: this.state.seq }),
      known: () => chat.knownKeys(this.state),
      liveDiffs: () => this.showLiveDiffs,
      onFrame: (frame, text) => this.handle(frame, text),
      onState: (state) => this.linkChanged(state),
      onFrameError: (error, frame) => this.frameFailed(error, frame),
    });
    this.session = session;
    session.start();
  }

  /** Reloads everything from the server, for a reply the app may have
   *  missed; local history stays. True once the full state arrived. */
  refreshAll(this: AppStore): Promise<boolean> {
    const session = this.session;
    if (!session) return Promise.resolve(false);
    return new Promise((resolve) => {
      this.refreshing.push(resolve);
      if (this.refreshing.length > 1) return;
      const refresh = ++this.refreshes;
      session.resync();
      this.changed();
      setTimeout(() => {
        if (refresh !== this.refreshes || !this.refreshing.length) return;
        for (const done of this.refreshing.splice(0)) done(false);
        this.changed();
      }, 10_000);
    });
  }

  /** A refresh asked for the full state, which has not arrived yet. */
  get isRefreshing(): boolean {
    const self = this as unknown as AppStore;
    return self.refreshing.length > 0;
  }

  /** The network changed: gone, the link reads as down; back, or over another
   *  kind of link, the connection is replaced at once with the backoff reset.
   *  `moved` is a change the browser reported without saying the kind of
   *  link, as desktop Chromium does: the link is pinged and replaced if silent. */
  pathChanged(this: AppStore, next: NetworkPath = currentPath(), moved = false) {
    const previous = this.networkPath;
    this.networkPath = next;
    if (!next.online) return this.session?.down();
    if (pathReconnects(next, previous)) {
      if (this.session) this.session.reconnect();
      else this.start();
    } else if (moved && !next.via) this.session?.probe();
  }

  reconnectNow(this: AppStore) {
    if (!this.session) this.start();
    else this.session.nudge();
  }

  /** A snapshot's, welcome's, or `workers` event's list; an empty one is no fleet. True if it changed. */
  takeWorkers(this: AppStore, workers: readonly WorkerAddress[]): boolean {
    if (JSON.stringify(workers) === JSON.stringify(this.workerList)) return false;
    this.workerList = workers;
    writeHere("workerList", workers.length ? workers : null);
    return true;
  }

  onUnpair(this: AppStore, forget: () => void) {
    this.unpairHooks.push(forget);
  }

  async unpair(this: AppStore) {
    for (const forget of this.unpairHooks) forget();
    // As it is now: another tab may have turned them on, or given them to another server, since this one opened.
    const pushed = pushesOn();
    const unsubscribed = pushed ? webPush.unsubscribe().catch(() => {}) : undefined;
    if (pushed) writeLocal("webPush", false);
    this.pushEnabled = false;
    this.session?.stop();
    this.session = undefined;
    credentials.clear();
    this.held.clear();
    this.firstSent.clear();
    this.askAgain.clear();
    this.lostUploading.clear();
    await heldSends.clear();
    this.cancelSave();
    await persistence.clear();
    await this.blobs.clear();
    this.media.clear();
    await this.marks.clear();
    await keptMedia.clear();
    await this.subtitles.clear();
    this.kept = [];
    await keptVoice.save([]);
    await this.log.clear();
    this.state = chat.emptyState();
    // Nothing on its way to this server goes to the next one paired. Their
    // messages went with the state, so none is saved again as failed.
    this.unanswered.clear();
    for (const clientId of [...this.uploading.keys()]) this.stopUpload(clientId);
    for (const [id, pending] of [...this.requests]) if (pending.again) this.settle(id, { kind: "uncertain", message: REQUESTS.dropped });
    this.tasks = undefined;
    this.schedules = undefined;
    this.history = undefined;
    this.projectColors = undefined;
    this.uiSlots = [];
    this.uiPages = new Map();
    this.projectFiles = undefined;
    this.projects = undefined;
    this.launchOptions = undefined;
    this.dropCommands();
    this.resuming = new Map();
    this.opening = new Set();
    this.startRetries = new Set();
    this.renaming = new Set();
    this.stopping = new Set();
    this.forceStopping = new Set();
    this.restarting = new Set();
    this.interrupting = new Set();
    this.endVoiceMode();
    this.speaker.stop();
    this.drafts = {};
    this.draftMedia = {};
    await draftAttachments.clear();
    writeHere("draftMedia", null);
    this.collapsed = [];
    this.foldedTeams = [];
    writeHere("drafts", null);
    writeHere("collapsed", null);
    writeHere("foldedTeams", null);
    this.visits = {};
    writeHere("visits", null);
    this.takeWorkers([]);
    this.pairedWorker = undefined;
    writeHere("endpoints", null);
    this.server = undefined;
    this.hasCredentials = false;
    this.link = { kind: "idle" };
    location.hash = "#/";
    this.updateBadge();
    this.changed();
    if (!apart) return;
    // On the next server, or to pair with one: its policy names those paired alone. A reload would cut
    // off the end of its pushes, which a browser that is offline may never report.
    await Promise.race([unsubscribed, new Promise((resolve) => setTimeout(resolve, UNSUBSCRIBE_MS))]);
    location.reload();
  }

  /** The first connection failed: whether its host is off, or refuses this page. */
  async askShutOut(this: AppStore) {
    const server = this.direct?.url ?? this.server;
    if (!apart || this.wasOnline || !server || !(await answers(server)) || this.wasOnline) return;
    this.shutOut = new URL(server).host;
    this.changed();
  }

  linkChanged(this: AppStore, state: LinkState) {
    if (state.kind === "online") {
      this.wasOnline = true;
      this.shutOut = undefined;
      this.misses = 0;
    } else if (state.kind === "waiting" && this.link.kind !== "waiting") {
      this.misses++;
      void this.askShutOut();
    }
    this.link = state;
    if (state.kind !== "online") {
      this.log.disconnected();
      // Sends the old connection carried will hear nothing more. Each goes again
      // once on the next, under its own ID, and waits as sending; one that already
      // did waits as failed for the owner, cleared if Vendetta had it after all.
      // An upload under way resumes from what Vendetta holds once a connection is back.
      for (const [clientId, held] of [...this.unanswered]) if (held.again) this.unanswered.delete(clientId);
      const [failed, unconfirmed] = chat.failUnconfirmed(this.state, [...this.uploading.keys(), ...this.preparing, ...this.unanswered.keys(), ...this.held]);
      if (unconfirmed.length) {
        this.state = failed;
        this.record(unconfirmed);
        this.updateBadge();
        this.scheduleSave();
      }
      // A dropped connection ends the call on the server.
      this.voiceCall?.dropped();
      // Replies to fetches and requests on the old connection will not arrive.
      for (const id of [...this.blobWaiters.keys()]) this.failFetch(id);
      // A stop or an interrupt goes again once on the next, as a send does.
      for (const [id, pending] of [...this.requests]) if (!pending.again || pending.again.sent) this.settle(id, { kind: "uncertain", message: REQUESTS.dropped });
      for (const id of [...this.pageSends.keys()]) this.settlePageSend(id, { kind: "uncertain", message: PAGE_SEND_DROPPED });
      // Uploads resume from what Vendetta holds once a connection is back.
      this.videoUploads.dropped();
    }
    if (state.kind === "online") {
      this.sendUnanswered();
      this.videoUploads.online();
      // Agents may have changed while away: each chat asks again for its commands.
      this.dropCommands();
      // A dropped connection took this device out of command mode.
      if (this.command) this.sendCommand();
      this.sendPresence();
      this.sendKeys();
      if (this.pageLink) void this.openPageLink(this.pageLink);
      // The old connection's follows ended with it: follow again, and hear what changed meanwhile.
      this.rewatchPages();
      this.openLinkedReference();
      // Changes made while disconnected aren't replayed, so lists shown before are reread.
      this.refreshSchedules();
      void this.refreshProjectFiles();
      if (this.state.personalHub || this.tasks) this.refreshTasks();
      // The server's config may have changed: launch options read before are read again.
      if (this.launchOptions) void this.refreshLaunchOptions();
      this.colorsAt = 0;
      this.readColors();
      this.reopenUiPages();
      this.log.connected();
    }
    if (state.kind === "refused") {
      const saved = this.hasCredentials ? credentials.load() : undefined;
      const refusal = kit.linkRefusal(state.code, saved?.server, this.server ?? "");
      if (refusal === "saved_token" && saved) {
        // A refused code leaves this browser's pairing as it was.
        this.showToast(state.message, true);
        this.device = saved.device;
        this.connect(saved.server, { kind: "token", token: saved.token });
      } else if (refusal === "say") {
        this.showToast(state.message, true);
      } else {
        this.pairingError = state.message;
        this.session = undefined;
      }
    }
    this.changed();
  }

  /**
   * Sends, stops, and interrupts the last connection wrote and heard nothing
   * of go again once, under the same IDs: Vendetta answers one it had with its
   * first reply and runs nothing twice. Another server never had them, and would
   * run what the last one ran already: there they read as not confirmed.
   */
  sendUnanswered(this: AppStore) {
    for (const [clientId, held] of [...this.unanswered]) {
      if (held.again) continue;
      if (chat.findLocal(this.state, clientId)?.delivery !== "sending") {
        this.unanswered.delete(clientId);
        continue;
      }
      if (held.server !== this.direct?.id) {
        this.unanswered.delete(clientId);
        this.failLocal(clientId, UNCONFIRMED);
        continue;
      }
      held.again = true;
      void this.sendOwned(held.frame, clientId, true);
    }
    for (const [id, pending] of [...this.requests]) {
      if (!pending.again || pending.again.sent) continue;
      pending.again.sent = true;
      if (pending.again.server !== this.direct?.id || !this.sendFrame(pending.again.frame)) this.settle(id, { kind: "uncertain", message: REQUESTS.dropped });
    }
  }

  /**
   * A frame this client could not apply, most likely onto a state saved by an
   * older build: that state is dropped, here and in storage, and the server sends
   * everything again on the same link. Once more soon after, it is said, and
   * the link stays as it is, never closed and reopened in a loop.
   */
  frameFailed(this: AppStore, error: unknown, frame?: Record<string, unknown>) {
    const what = frame?.type ? `a ${String(frame.type)} update` : "an update";
    const now = Date.now();
    if (now - this.startedOver < 60_000) {
      this.showToast(`Couldn't read ${what} from Vendetta: ${error instanceof Error ? error.message : String(error)}`, true);
      return;
    }
    this.startedOver = now;
    // A page left open across an update runs the old client against the new server: it loads the new one.
    void newBuild()
      .catch(() => false)
      .then((newer) => {
        if (newer) location.reload();
        else this.startOver(error);
      });
  }

  /** Drops the state held, here and in storage, and has the server send everything again. */
  startOver(this: AppStore, error: unknown) {
    console.warn("Vendetta: starting over from the server's state", error);
    this.cancelSave();
    void persistence.clear();
    this.state = chat.emptyState();
    this.changed();
    this.session?.resync();
  }

  /** Keeps when each chat's turn was first seen running here. */
  noteRunning(this: AppStore) {
    for (const id of this.runningSince.keys()) if (!this.state.topics[id]) this.runningSince.delete(id);
    for (const { id, state } of Object.values(this.state.topics)) {
      if (state !== "running") this.runningSince.delete(id);
      else if (!this.runningSince.has(id)) this.runningSince.set(id, Date.now());
    }
  }

  handle(this: AppStore, frame: Record<string, unknown>, text?: string) {
    // A batch's events are applied in one pass, so views redraw once.
    const events = frame.type === "events" && Array.isArray(frame.events) ? (frame.events as Record<string, unknown>[]) : [frame];
    for (const event of events) this.observeInspection(event);
    const stateBefore = this.state;
    const topicsBefore = this.state.topics;
    const [next, effects] = chat.apply(this.state, frame, text);
    this.state = next;
    // A chat that moved project ends the hand fold made under its old one.
    if (next !== stateBefore) this.syncOverride();
    if (frame.type === "snapshot" && this.switching) {
      this.switching = false;
      this.carry(this.carrySwitch.landed(JSON.stringify(this.carryTopics()), JSON.stringify(this.drafts)));
      if (this.carrySwitch.isWaiting()) {
        clearTimeout(this.carryTimer);
        this.carryTimer = setTimeout(() => this.carryGiveUp(), testMs("CARRY", kit.carryWaitMs()));
      }
    } else if (this.carryWaiting.size && this.state.topics !== topicsBefore) {
      this.carry(this.carrySwitch.named(JSON.stringify(this.carryTopics()), JSON.stringify(this.drafts)));
      if (!this.carrySwitch.isWaiting()) clearTimeout(this.carryTimer);
    }
    if (this.state.topics !== topicsBefore) {
      this.openPendingPush();
      this.noteRunning();
    }
    if (this.history && historyMoved(topicsBefore, this.state.topics)) this.historySoon();
    for (const event of events) {
      if (this.takeUi(event)) continue;
      if (event.type === "log") {
        this.log.told(typeof event.worker === "string" ? event.worker : undefined);
        continue;
      }
      if (event.type === "page_state") {
        this.pageStateHeard(event);
        continue;
      }
      if (event.type === "ui_action_result" && typeof event.request === "string") {
        this.settle(event.request, event.ok === true ? { kind: "done", value: event } : { kind: "failed", message: typeof event.message === "string" ? event.message : "The plugin refused" });
        continue;
      }
      // Pushed whenever a file is found, edited, or trusted, or a declared agent's state changes.
      if (event.type === "project_files") this.projectFiles = parseProjectFiles(event.files);
      if (event.type === "snapshot" || event.type === "welcome" || event.type === "harnesses") {
        this.harnesses = parseHarnesses(event.harnesses);
        setKnownHarnesses(this.harnesses);
        if (this.launchOptions) this.launchOptions = withHarnesses(this.launchOptions, this.harnesses);
      }
      if (event.type === "upload_status") this.videoUploads.status(event as unknown as Wire.UploadStatus);
      if (event.type === "snapshot" || event.type === "welcome") this.voiceConversation = (event.features as Wire.Features | undefined)?.voice_conversation === true;
      if (event.type === "snapshot" || event.type === "welcome" || event.type === "features") this.workerOutdated = (event.features as Wire.Features | undefined)?.worker_outdated === true;
      if (event.type === "voice_started") {
        const started = event as unknown as Wire.VoiceCallStarted;
        this.settle(started.request, started.ok ? { kind: "done", value: started } : { kind: "failed", message: started.message ?? "Vendetta didn't start the conversation." });
        continue;
      }
      if (event.type === "voice") this.voiceCall?.voice(event as unknown as Wire.VoiceCall);
      if (event.type === "voice_provider") this.voiceCall?.provider(event as unknown as Wire.VoiceCallProvider);
      if (event.type === "lost" && Array.isArray(event.sends)) void this.sendLost(event.sends as LostSend[]);
      if ((event.type === "delivered" || event.type === "outcome") && event.id != null) this.passedOn(String(event.id));
      if (event.type !== "message") continue;
      const message = event.message as Record<string, unknown>;
      const client = typeof message?.client_id === "string" ? message.client_id : undefined;
      const uploads = client ? this.localUploads.get(client) : undefined;
      // A kept voice note follows its message and its attachments' new names, after a reload too.
      const note = message?.from === "owner" && client ? this.kept.find((k) => k.clientId === client) : undefined;
      if (message?.from === "owner" && client && uploads) {
        // Our own uploads are cached under their server IDs without a download; a kept note's stays kept.
        const ids = ((message.blobs as { id: string }[] | undefined) ?? []).map((b) => b.id);
        // They stay kept under the client ID too, to send again should Vendetta lose it before passing it on.
        ids.forEach((id, index) => {
          // An uploaded one streams from Vendetta like an agent's media.
          if (uploads[index] && !uploaded(uploads[index])) this.blobs.store(id, uploads[index].data, !!note);
        });
      }
      if (note) {
        const ids = ((message.blobs as { id: string }[] | undefined) ?? []).map((b) => b.id);
        // Without our upload in memory, the audio is still under its local name.
        if (!uploads) ids.forEach((id, index) => void this.blobs.blob(`local-${client}-${index}`).then((data) => data && (this.blobs.store(id, data, true), this.blobs.remove(`local-${client}-${index}`))));
        note.message = String(message.id);
        note.blobs = ids;
        this.saveKept();
      }
    }
    if (frame.type === "snapshot") for (const client of [...this.localUploads.keys()]) {
      const message = chat.findLocal(this.state, client);
      if (message && PASSED_ON.has(message.delivery ?? "")) this.letGo(client, message.blobs.length);
    }
    // What failed while a worker restarted or the relay moved stays failed until a reconnect (or a new blob ID).
    if (frame.type === "welcome") this.fetchAgain();
    if (frame.type === "welcome" || frame.type === "snapshot") void this.sendHeld();
    this.settleHeld();
    // A worker that stands in for the paired server may not know a chat just started.
    if (events.some((event) => (event.type === "snapshot" && !this.direct) || event.type === "topic_deleted")) this.forgetGone(stateBefore);
    this.reconcileKept();
    this.marks.settle();
    if (frame.type === "snapshot") this.marks.prune();
    this.rememberVoiceLimit();
    for (const effect of effects) {
      switch (effect.type) {
        case "connected":
          // Each connection names this browser's subscription again, as the iPhone app sends its token.
          void this.syncPush();
          break;
        case "resynced":
          for (const done of this.refreshing.splice(0)) done(true);
          break;
        case "getMessage":
          // A running turn's change that does not build on our copy: the server answers with the message.
          this.sendFrame({ type: "get_message", topic: effect.topic ?? null, id: effect.id });
          break;
        case "older":
          this.askOlder(effect.topic, effect.before);
          break;
        case "paired":
          if (this.server) {
            credentials.save({ server: this.server, token: effect.token, device: effect.device });
            this.hasCredentials = true;
            this.device = effect.device;
            // On that server, whose chats are not kept as this page's.
            if (apart) {
              this.over = true;
              location.reload();
            }
          }
          break;
        case "rejected":
          if (effect.code !== "unauthorized" && effect.code !== "pairing") this.showToast(effect.message, true);
          break;
        case "toast":
          if (effect.warning) this.showWarning(effect.text);
          else this.showToast(effect.text);
          break;
        case "sendFailed":
          this.unanswered.delete(effect.clientId);
          this.noteWent(effect.clientId, undefined, true);
          // Kept at once: a failed note must survive the page closing right after.
          this.flush();
          this.showToast(effect.message, true);
          this.settlePageSend(effect.clientId, { kind: "failed", message: effect.message });
          break;
        case "sent":
          this.unanswered.delete(effect.clientId);
          this.settleHeld(effect.clientId);
          this.settlePageSend(effect.clientId, { kind: "done", value: effect.id });
          break;
        case "incoming":
          if (this.isViewing(effect.message.topic)) this.markRead(effect.message.topic);
          // An alert that sounds says so itself.
          else if (!soundFor(effect.message, Date.now())) this.notify(effect.message);
          break;
        case "alerted": {
          const sound = soundFor(effect.message, Date.now());
          if (sound) this.alert(effect.message, sound);
          if (this.isViewing(effect.message.topic)) this.markRead(effect.message.topic);
          break;
        }
        case "blob": {
          const url = this.blobs.store(effect.id, base64ToBlob(effect.data, effect.mime));
          clearTimeout(this.blobDeadlines.get(effect.id));
          this.blobDeadlines.delete(effect.id);
          this.unfetched.fetched(effect.id);
          clearTimeout(this.fetchLater.get(effect.id));
          this.fetchLater.delete(effect.id);
          this.blobWaiters.get(effect.id)?.forEach((resolve) => resolve(url));
          this.blobWaiters.delete(effect.id);
          break;
        }
        case "tasks":
          this.tasks = effect.list;
          this.tasksLoading = false;
          break;
        case "requestFailed":
          if (effect.request === "fetch") {
            // The server no longer holds this attachment.
            for (const id of [...this.blobWaiters.keys()]) if (!this.blobs.url(id)) this.failFetch(id);
          } else if (effect.request === "tasks") {
            this.tasksLoading = false;
            this.tasks = { available: false, message: effect.message, tasks: [], timezone: "UTC", pending: 0 };
          } else {
            this.showToast(effect.message, true);
          }
          break;
        case "projects":
          // Only once read: a screen that offers projects reads them when it opens.
          if (this.projects) void this.refreshProjects();
          break;
        case "unshared": {
          // Its chat is gone: never left open with a composer that would send elsewhere.
          if (this.route.kind === "topic" && this.route.topic === effect.topic) this.show({ kind: "home" });
          // One notice for a project's chats going together.
          const text = `${effect.by} no longer shares ${effect.project} with you`;
          if (this.toast?.text !== text) this.showWarning(text);
          break;
        }
        case "narrationPart":
          this.requests.get(effect.request)?.part?.(effect);
          break;
        case "result": {
          const r = effect.result;
          if (r.request.startsWith(FETCH_PREFIX)) {
            // The server no longer holds this attachment.
            this.failFetch(r.request.slice(FETCH_PREFIX.length));
            break;
          }
          const message = r.message ?? "Request failed";
          this.settle(r.request, r.ok ? { kind: "done", value: r.value } : r.uncertain ? { kind: "uncertain", message } : { kind: "failed", message, ...(r.reason ? { reason: r.reason } : {}), ...(r.busy ? { busy: true } : {}) });
          break;
        }
        default:
          break;
      }
    }
    this.settleStarting();
    // A resumed conversation without a chat shows live only in history.
    if ([...this.resuming.values()].some((r) => !r.topic) && events.some((e) => e.type === "topic" || e.type === "snapshot")) {
      clearTimeout(this.historyRecheck);
      this.historyRecheck = setTimeout(() => this.refreshHistory(), 500);
    }
    // Voice mode reads the chat as this frame left it.
    this.voiceMode?.update();
    this.commandLine?.update();
    this.startAsked();
    // Read here or anywhere, or answered: those notices are done.
    const clears = events.flatMap((e): webPush.Cleared[] => {
      const topic = typeof e.topic === "string" ? e.topic : null;
      if (e.type === "read" && typeof e.upto === "string") return [{ topic, upto: e.upto }];
      if (e.type === "buttons_cleared" && typeof e.id === "string") return [{ topic, message: e.id }];
      return [];
    });
    // Another server's notices name other chats by the same ids.
    if (this.pushEnabled && pushesFromHere()) webPush.closeShown(clears).catch(() => {});
    this.updateBadge();
    if (this.state !== stateBefore) this.scheduleSave(3000, 15_000);
    this.changed();
  }

  cancelSave(this: AppStore) {
    clearTimeout(this.saveTimer);
    this.saveTimer = undefined;
    this.saveDeadline = Infinity;
  }

  scheduleSave(this: AppStore, delayMs = 800, maxWaitMs = delayMs) {
    const now = Date.now();
    this.saveDeadline = Math.min(this.saveDeadline, now + maxWaitMs);
    const wait = Math.max(0, Math.min(now + delayMs, this.saveDeadline) - now);
    clearTimeout(this.saveTimer);
    this.saveTimer = setTimeout(() => this.flush(), wait);
  }

  flush(this: AppStore) {
    this.cancelSave();
    if (this.over) return;
    void persistence.save(this.state);
    void this.log.save();
  }

  sendFrame(this: AppStore, frame: unknown): boolean {
    return this.session?.send(frame) ?? false;
  }

  get isOnline(): boolean {
    const self = this as unknown as AppStore;
    return self.link.kind === "online";
  }
}

/**
 * Whether the server now serves another build of this client than the one
 * running: its page names another script. False when it cannot be told.
 */
export async function newBuild(): Promise<boolean> {
  try {
    const running = document.querySelector<HTMLScriptElement>("script[type=module][src]")?.getAttribute("src");
    if (!running) return false;
    const page = await (await fetch(location.pathname, { cache: "no-store" })).text();
    const served = /<script[^>]*type="module"[^>]*src="([^"]+)"/.exec(page)?.[1];
    return !!served && served !== running;
  } catch {
    return false;
  }
}
