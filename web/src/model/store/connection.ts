// Connection lifecycle, pairing, endpoint switching, frame dispatch, and persistence flush.
import { soundFor } from "../../kit/alerts";
import * as chat from "../../kit/chatState";
import { Endpoints, type WorkerAddress } from "../../kit/connect";
import { type Fault, faultName, faultPlaces, frameName, kindOf } from "../../kit/faults";
import { setKnownHarnesses } from "../../kit/harnesses";
import { defaultsMissing, parseHarnesses, withHarnesses } from "../../kit/launch";
import { arr, obj } from "../../kit/models";
import { parseProjectFiles } from "../../kit/projectFiles";
import * as kit from "../../kit/rust";
import { historyMoved } from "../../kit/support";
import type * as Wire from "../../kit/wire";
import { answers } from "../hosts";
import { keptMedia } from "../kept";
import * as webPush from "../push";
import { here, pushesFromHere, pushesOn } from "../servers";
import { type Credentials, type LinkState, type NetworkPath, Session, pathReconnects } from "../session";
import { base64ToBlob, credentials, draftAttachments, heldSends, keptVoice, persistence, readHere, writeHere, writeLocal } from "../storage";
import { uploads as uploaded } from "../upload";
import type { AppStore } from "../store";
import { FETCH_PREFIX, PAGE_SEND_DROPPED, REQUESTS, currentPath } from "./types";

/** How long unpairing waits for the browser to end its push subscription. */
const UNSUBSCRIBE_MS = 5000;
/** The least time between two toasts about frames that failed, and between two times the server is asked for everything over them. */
const FAULT_MS = 60_000;

/** Runs one step of taking a frame and notes its failure, which costs the other steps nothing. */
type Attempt = (step: string, act: () => void) => void;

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
    this.webBase = undefined;
    this.connect(url, { kind: "pairing", code, deviceName });
    this.changed();
    return true;
  }

  connect(this: AppStore, url: string, creds: Credentials) {
    this.wasOnline = false;
    this.shutOut = undefined;
    this.misses = 0;
    // A coordinator's workers, kept from the last run.
    const endpoints = new Endpoints(url);
    this.endpoints = endpoints;
    const saved = readHere<string | null>("endpoints", null);
    if (saved) endpoints.load(saved);
    this.coordinator = endpoints.hasWorkers();
    this.pairedWorker = endpoints.pairedWorker();
    const session = new Session({
      url,
      endpoints,
      onEndpoint: () => {
        writeHere("endpoints", endpoints.save());
        const coordinator = endpoints.hasWorkers();
        const paired = endpoints.pairedWorker();
        if (coordinator === this.coordinator && paired === this.pairedWorker) return;
        // A worker that names no `self_worker` any more left its coordinator: its fleet goes.
        if (this.pairedWorker && !paired) this.takeWorkers([]);
        this.coordinator = coordinator;
        this.pairedWorker = paired;
        this.changed();
      },
      // A worker linked or dropped off: its chats' rows and screens read it.
      onWorkers: (workers) => this.workersChanged(workers),
      credentials: creds,
      resume: () => ({ epoch: this.state.epoch, seq: this.state.seq }),
      liveDiffs: () => this.showLiveDiffs,
      onFrame: (frame, text) => this.handle(frame, text),
      onState: (state) => this.linkChanged(state),
      onFrameError: (error, frame) => this.frameFailed({ step: "link", error }, frame),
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

  /** Handles a `workers` update from the session: refreshes launch options once when an offline worker links again. */
  workersChanged(this: AppStore, workers: readonly WorkerAddress[]) {
    const wasLinked = new Set(this.workerList.filter((w) => w.state === "linked").map((w) => w.id));
    if (!this.takeWorkers(workers)) return;
    const cameBack = workers.some((w) => w.state === "linked" && !wasLinked.has(w.id));
    this.log.refresh();
    this.changed();
    // What waited for a computer now linked goes.
    this.sendAllWaiting();
    if (cameBack && this.link.kind === "online") void this.refreshLaunchOptions();
  }

  onUnpair(this: AppStore, forget: () => void) {
    this.unpairHooks.push(forget);
  }

  async unpair(this: AppStore) {
    for (const forget of this.unpairHooks) forget();
    // As it is now: another tab may have turned them on, or given them to another server, since this one opened.
    const pushed = pushesOn();
    const unsubscribed = pushed ? webPush.unsubscribe().catch(() => {}) : undefined;
    if (pushed) {
      writeLocal("webPush", false);
      writeLocal("pushInPage", null);
    }
    this.pushEnabled = false;
    this.session?.stop();
    this.session = undefined;
    clearTimeout(this.askAgainTimer);
    this.askAgainTimer = undefined;
    for (const timer of this.restingChats.values()) clearTimeout(timer);
    this.restingChats.clear();
    // Nothing more is saved here, whatever still ends meanwhile.
    this.over = true;
    credentials.clear();
    this.recorded.clear();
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
    this.unsentReads.clear();
    // Nothing on its way to this server goes to the next one paired. Their
    // messages went with the state, so none is saved again as failed.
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
    this.clearMoving();
    this.moveUnsupported = false;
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
    this.queueing = new Set();
    this.endVoiceMode();
    this.speaker.stop();
    this.drafts = {};
    this.draftMedia = {};
    await draftAttachments.clear();
    this.collapsed = [];
    this.foldedTeams = [];
    this.visits = {};
    this.takeWorkers([]);
    this.pairedWorker = undefined;
    this.server = undefined;
    this.hasCredentials = false;
    this.link = { kind: "idle" };
    location.hash = "#/";
    this.updateBadge();
    this.changed();
    // On the next server, or to pair with one: its policy names those paired alone. A reload would cut
    // off the end of its pushes, which a browser that is offline may never report.
    await Promise.race([unsubscribed, new Promise((resolve) => setTimeout(resolve, UNSUBSCRIBE_MS))]);
    location.reload();
  }

  /** The first connection failed: whether its host is off, or refuses this page. */
  async askShutOut(this: AppStore) {
    const server = this.server;
    if (this.wasOnline || !server || !(await answers(server)) || this.wasOnline) return;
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
      chat.unlinked(this.state);
      this.liveTextSent = undefined;
      this.notifyLiveText(this.textListeners.keys());
      this.log.disconnected();
      // Sends the old connection carried will hear nothing more: each goes again on the
      // next, under its own ID, and those never written wait, and say so.
      // An upload under way resumes from what Vendetta holds once a connection is back.
      const [failed, unconfirmed] = chat.failUnconfirmed(this.state, [...this.uploading.keys(), ...this.underWay.keys()]);
      this.state = failed;
      if (unconfirmed.length) {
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
      this.syncLiveText();
      // The old connection's follows ended with it: follow again, and hear what changed meanwhile.
      this.rewatchPages();
      // Changes made while disconnected aren't replayed, so lists shown before are reread.
      this.refreshSchedules();
      void this.refreshProjectFiles();
      if (this.state.personalHub || this.tasks) this.refreshTasks();
      // Launch options tell which computers and harnesses support headless switching, and stay fresh across reconnects.
      void this.refreshLaunchOptions();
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
   * Stops and interrupts the last connection wrote and heard nothing
   * of go again once, under the same IDs: Vendetta answers one it had with its
   * first reply and runs nothing twice.
   */
  sendUnanswered(this: AppStore) {
    for (const [id, pending] of [...this.requests]) {
      if (!pending.again || pending.again.sent) continue;
      pending.again.sent = true;
      if (!this.sendFrame(pending.again.frame)) this.settle(id, { kind: "uncertain", message: REQUESTS.dropped });
    }
  }

  /**
   * Says that a frame failed somewhere: each in the console, one in a while in a toast. A page left
   * open across an update runs the old client against the new server: it loads the new one.
   */
  frameFailed(this: AppStore, fault: Fault, frame?: Record<string, unknown>) {
    const said = `${frameName(frame)}, ${faultName(fault)}`;
    console.error(`Vendetta: a frame from the server failed: ${said}${faultPlaces(fault)}`);
    const now = Date.now();
    if (now - this.faultSaid < FAULT_MS) return;
    this.faultSaid = now;
    void newBuild()
      .catch(() => false)
      .then((newer) => newer && location.reload());
    this.showToast(`Couldn't read an update from Vendetta: ${said}`, true);
  }

  /** Has the server send everything again: soon, as a frame that fails each time must not make a loop, and once for all that ask meanwhile. */
  askAgain(this: AppStore) {
    if (this.askAgainTimer) return;
    const ask = () => {
      this.askAgainTimer = undefined;
      this.askedAgain = Date.now();
      this.session?.resync();
    };
    const wait = this.askedAgain + FAULT_MS - Date.now();
    if (wait > 0) this.askAgainTimer = setTimeout(ask, wait);
    else ask();
  }

  /** Drops the state held, here and in storage, as its engine can't be read any more, and has the server send everything again. */
  startOver(this: AppStore) {
    console.warn("Vendetta: starting over from the server's state");
    this.cancelSave();
    this.clearMoving();
    void persistence.clear();
    this.state = chat.emptyState();
    // What only this browser has comes back before what the server says.
    try {
      this.loadHeld(heldSends.load());
    } catch (error) {
      console.error("Vendetta: what is unsent could not be put back", error);
    }
    this.askAgain();
    this.changed();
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
    const faults: Fault[] = [];
    const attempt: Attempt = (step, act) => {
      try {
        act();
      } catch (error) {
        faults.push({ step, error });
      }
    };
    try {
      if (frame.type === "reply_text") this.takeLiveText(frame, text, faults);
      else this.takeFrame(frame, text, faults, attempt);
    } catch (error) {
      // Nothing goes on from an engine that can't be read.
      faults.push(error instanceof chat.EngineLost ? error.fault : { step: "state", error });
      attempt("starting over", () => this.startOver());
      this.changed();
    }
    // The first is the cause, if they have one: the toast names it.
    for (const fault of faults) this.frameFailed(fault, frame);
  }

  takeLiveText(this: AppStore, frame: Record<string, unknown>, text: string | undefined, faults: Fault[]) {
    const before = this.state;
    const [next, written, lost] = chat.applyLiveText(before, frame, text);
    this.state = next;
    faults.push(...lost);
    this.notifyLiveText(written);
    if (next === before) return;
    this.scheduleSave(3000, 15_000);
    this.changed();
  }

  /** The state is taken first; then every step is its own `attempt`. */
  takeFrame(this: AppStore, frame: Record<string, unknown>, text: string | undefined, faults: Fault[], attempt: Attempt) {
    const stateBefore = this.state;
    const topicsBefore = stateBefore.topics;
    const [next, effects, failed] = chat.apply(stateBefore, frame, text);
    this.state = next;
    faults.push(...failed);
    if (failed.some((fault) => fault.lost)) attempt("asking again", () => this.askAgain());
    // A batch's events are applied in one pass, so views redraw once.
    const events = frame.type === "events" ? arr(frame.events).map(obj) : [frame];
    for (const event of events) attempt("inspection", () => this.observeInspection(event));
    attempt("chats", () => {
      // A chat that moved project ends the hand fold made under its old one.
      if (next !== stateBefore) this.syncOverride();
      if (next.topics !== topicsBefore) {
        this.openPendingPush();
        this.noteRunning();
      }
      if (this.history && historyMoved(topicsBefore, this.state.topics)) this.historySoon();
    });
    for (const event of events) attempt(`event ${kindOf(event.type)}`, () => {
      if (this.takeUi(event)) return;
      if (event.type === "log") {
        this.log.told(typeof event.worker === "string" ? event.worker : undefined);
        return;
      }
      if (event.type === "page_state") {
        this.pageStateHeard(event);
        return;
      }
      if (event.type === "ui_action_result" && typeof event.request === "string") {
        this.settle(event.request, event.ok === true ? { kind: "done", value: event } : { kind: "failed", message: typeof event.message === "string" ? event.message : "The plugin refused" });
        return;
      }
      // Pushed whenever a file is found, edited, or trusted, or a declared agent's state changes.
      if (event.type === "project_files") this.projectFiles = parseProjectFiles(event.files);
      if (event.type === "snapshot" || event.type === "welcome" || event.type === "harnesses") {
        const before = this.harnesses;
        this.harnesses = parseHarnesses(event.harnesses);
        setKnownHarnesses(this.harnesses);
        if (this.launchOptions) this.launchOptions = withHarnesses(this.launchOptions, this.harnesses);
        // One that only now runs says what it starts with.
        if (event.type === "harnesses" && defaultsMissing(this.launchOptions, before, this.harnesses, this.ownWorkerName())) void this.refreshLaunchOptions();
      }
      if (event.type === "upload_status") this.videoUploads.status(event as unknown as Wire.UploadStatus);
      if (event.type === "snapshot" || event.type === "welcome") {
        this.voiceConversation = (event.features as Wire.Features | undefined)?.voice_conversation === true;
        this.moveUnsupported = false;
        this.webBase = typeof event.web_base === "string" ? event.web_base : undefined;
      }
      if (event.type === "snapshot" || event.type === "welcome" || event.type === "features") this.workerOutdated = (event.features as Wire.Features | undefined)?.worker_outdated === true;
      if (event.type === "voice_started") {
        const started = event as unknown as Wire.VoiceCallStarted;
        this.settle(started.request, started.ok ? { kind: "done", value: started } : { kind: "failed", message: started.message ?? "Vendetta didn't start the conversation." });
        return;
      }
      if (event.type === "voice") this.voiceCall?.voice(event as unknown as Wire.VoiceCall);
      if (event.type === "voice_provider") this.voiceCall?.provider(event as unknown as Wire.VoiceCallProvider);
      if (event.type !== "message") return;
      const message = event.message as Record<string, unknown>;
      // A note that mentions this person is pushed to them, and is no incoming reply.
      const noted = message?.note && !message.history ? chat.find(this.state, message.topic as string | undefined, String(message.id)) : undefined;
      if (noted && !chat.find(stateBefore, noted.topic, noted.id) && !this.isViewing(noted.topic)) this.notify(noted);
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
    });
    // What failed while a worker restarted or the relay moved stays failed until a reconnect (or a new blob ID).
    if (frame.type === "welcome") attempt("fetches", () => this.fetchAgain());
    attempt("waiting messages", () => {
      const named = events.some((event) => event.type === "topic" && !!(event.topic as Wire.Topic).fleet_key && !stateBefore.topics[(event.topic as Wire.Topic).id]?.fleetKey);
      // What was written to a starting chat waited here for its agent, to a group for who keeps it.
      const ready = events.some((event) => {
        if (event.type !== "topic") return false;
        const topic = event.topic as Wire.Topic;
        const before = stateBefore.topics[topic.id];
        return (!!before?.start && !topic.start) || (!!before?.groupChat?.away && !topic.group_chat?.away);
      });
      const lost = events.some((event) => event.type === "lost");
      if (frame.type === "welcome" || frame.type === "snapshot" || named || ready || lost) this.sendAllWaiting();
    });
    attempt("kept messages", () => {
      this.settleHeld();
      const deleted = new Set(events.flatMap((event) => (event.type === "topic_deleted" ? [String(event.topic)] : [])));
      for (const id of deleted) this.clearMoving(id);
      if (deleted.size || frame.type === "snapshot") {
        this.forgetGone(stateBefore, deleted);
        // A deleted group's id makes none again.
        if (Object.values(stateBefore.topics).some((topic) => topic.groupChat && !this.state.topics[topic.id])) this.groupIds.clear();
      }
      this.reconcileKept();
      this.marks.settle();
      if (frame.type === "snapshot") this.marks.prune();
      if (deleted.size) this.marks.prune(deleted);
    });
    attempt("inspection", () => {
      if (this.inspection?.topic && this.state.topics[this.inspection.topic]?.headless) this.closeInspection();
    });
    attempt("voice limit", () => this.rememberVoiceLimit());
    for (const effect of effects) attempt(`effect ${effect.type}`, () => {
      switch (effect.type) {
        case "connected":
          // Each connection names this browser's subscription again, as the iPhone app sends its token.
          void this.syncPush();
          this.sendHeldReads();
          break;
        case "sendAgain":
          this.sendAgain(effect.topic, effect.afterMs);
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
            this.over = true;
            location.reload();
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
          this.record([effect.clientId]);
          // Kept at once: a failed note must survive the page closing right after.
          this.flush();
          // One forgotten with its chat was said already, with its words.
          if (!this.gone.delete(effect.clientId)) this.showToast(effect.message, true);
          this.settlePageSend(effect.clientId, { kind: "failed", message: effect.message });
          break;
        case "sent":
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
    });
    attempt("starting chats", () => {
      this.settleStarting();
      // A resumed conversation without a chat shows live only in history.
      if ([...this.resuming.values()].some((r) => !r.topic) && events.some((e) => e.type === "topic" || e.type === "snapshot")) {
        clearTimeout(this.historyRecheck);
        this.historyRecheck = setTimeout(() => this.refreshHistory(), 500);
      }
    });
    // Voice mode reads the chat as this frame left it.
    attempt("voice mode", () => this.voiceMode?.update());
    attempt("command line", () => this.commandLine?.update());
    attempt("asked start", () => this.startAsked());
    attempt("notices", () => {
      // Read here or anywhere, or answered: those notices are done.
      const clears = events.flatMap((e): webPush.Cleared[] => {
        const topic = typeof e.topic === "string" ? e.topic : null;
        if (e.type === "read" && typeof e.upto === "string") return [{ topic, upto: e.upto }];
        if (e.type === "buttons_cleared" && typeof e.id === "string") return [{ topic, message: e.id }];
        return [];
      });
      // Another server's notices name other chats by the same ids.
      webPush.closeShown(clears, (server) => (server ? server === here : pushesFromHere())).catch(() => {});
      this.updateBadge();
    });
    attempt("live text", () => this.syncLiveText());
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
