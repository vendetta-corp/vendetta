// Attachments, RPC requests, tool call details, narration, voice mode, command mode, and queue actions.
import * as chat from "../../kit/chatState";
import type { JobsAnswer } from "../../kit/jobs";
import { logFile } from "../../kit/log";
import { type MentionRef } from "../../kit/mentions";
import { type Ref } from "../../kit/references";
import { outOfReach } from "../../kit/rowLook";
import * as kit from "../../kit/rust";
import type * as Wire from "../../kit/wire";
import { commandFrame, earcon } from "../command";
import { CommandLine } from "../commandLine";
import { awayHosts } from "../priority";
import { type VoiceNote } from "../recorder";
import { VoiceMode, type VoiceOptions } from "../speech";
import { base64ToBlob, blobToBase64 } from "../storage";
import { VadListener } from "../vadListener";
import { VoiceCall } from "../voice/call";
import type { AppStore } from "../store";
import { FETCH_PREFIX, type NarrationPart, REQUESTS, type RequestOutcome, type Route } from "./types";

export class MediaAndVoiceSlice {
  // MARK: Attachments

  /** The object URL of an attachment, downloading it once when needed. */
  async blobUrl(this: AppStore, id: string): Promise<string | undefined> {
    const cached = this.blobs.url(id) ?? (await this.blobs.load(id));
    if (cached) return cached;
    if (!this.isOnline) return undefined;
    const file = logFile(id);
    if (file) return this.log.file(id, file);
    return new Promise((resolve) => {
      const waiting = this.blobWaiters.get(id);
      if (waiting) {
        waiting.push(resolve);
        return;
      }
      this.blobWaiters.set(id, [resolve]);
      // The request ID names the blob, so a refusal fails only its own fetch.
      if (!this.sendFrame({ type: "fetch", blob: id, request: FETCH_PREFIX + id })) {
        this.failFetch(id);
        return;
      }
      // A reply lost to a reconnect must not leave a spinner forever.
      this.blobDeadlines.set(id, setTimeout(() => this.failFetch(id), REQUESTS.fetchTimeoutMs));
    });
  }

  /**
   * A view stopped trying to fetch `id`: offered again after 30 s, then after 2 minutes, as a failure
   * on a connection that stays up passes; past those, it stays failed until a reconnect (or a new blob ID).
   */
  gaveUpFetch(this: AppStore, id: string) {
    const pause = this.unfetched.gaveUp(id);
    if (pause === undefined) return;
    this.fetchLater.set(
      id,
      setTimeout(() => {
        this.fetchLater.delete(id);
        if (!this.unfetched.pauseEnded(id)) return;
        this.fetchRounds.set(id, (this.fetchRounds.get(id) ?? 0) + 1);
        this.changed();
      }, pause),
    );
  }

  /** Offers again each attachment given up on before a reconnect, whose pauses start over. */
  fetchAgain(this: AppStore) {
    for (const id of this.unfetched.welcome()) {
      clearTimeout(this.fetchLater.get(id));
      this.fetchLater.delete(id);
      this.fetchRounds.set(id, (this.fetchRounds.get(id) ?? 0) + 1);
    }
  }

  /**
   * A kept video or audio file's streaming URL for this device, an hour long:
   * `gone` when the copy was removed since, `undefined` when it failed.
   */
  async mediaUrl(this: AppStore, id: string, fresh = false): Promise<{ url: string; expires: number } | { gone: true } | undefined> {
    const grant = await this.media.grant(id, fresh);
    if (grant.kind === "gone") return { gone: true };
    return grant.kind === "url" ? { url: grant.url, expires: grant.expires } : undefined;
  }

  failFetch(this: AppStore, id: string) {
    clearTimeout(this.blobDeadlines.get(id));
    this.blobDeadlines.delete(id);
    this.blobWaiters.get(id)?.forEach((resolve) => resolve(undefined));
    this.blobWaiters.delete(id);
  }

  // MARK: Requests

  /**
   * Sends a frame under a fresh request ID and waits for its own reply; `part` gets a narration's pieces before it.
   * A read the server refused as busy, having run nothing, is asked again under the same ID after a pause; a stop or an
   * interrupt written and unanswered when its connection drops goes once more on the next; nothing else is ever resent.
   */
  async request(this: AppStore, fields: Record<string, unknown>, timeout = 45, part?: (part: NarrationPart) => void): Promise<RequestOutcome> {
    const [read, again] = kit.requestKind(String(fields.type), typeof fields.action === "string" ? fields.action : "");
    const id = crypto.randomUUID();
    let outcome = await this.requestOnce(id, fields, timeout, part, !!again);
    for (let tries = 0; read && outcome.kind === "failed" && outcome.busy; tries++) {
      const pause = kit.requestBusyPause(tries);
      if (pause === undefined) break;
      await new Promise((resolve) => setTimeout(resolve, pause));
      outcome = await this.requestOnce(id, fields, timeout, part);
    }
    return outcome;
  }

  requestOnce(this: AppStore, id: string, fields: Record<string, unknown>, timeout: number, part?: (part: NarrationPart) => void, again = false): Promise<RequestOutcome> {
    const frame = { ...fields, request: id };
    return new Promise((resolve) => {
      const timer = setTimeout(() => this.settle(id, { kind: "uncertain", message: REQUESTS.timedOut }), timeout * 1000);
      this.requests.set(id, { resolve, timer, part, ...(again ? { again: { frame, sent: false } } : {}) });
      if (!this.sendFrame(frame)) this.settle(id, { kind: "failed", message: REQUESTS.offline });
    });
  }

  call(this: AppStore, kind: string, action: string, args?: unknown, timeout = 45): Promise<RequestOutcome> {
    const frame: Record<string, unknown> = { type: kind, action };
    if (args !== undefined) frame.args = args;
    return this.request(frame, timeout);
  }

  settle(this: AppStore, id: string, outcome: RequestOutcome) {
    const pending = this.requests.get(id);
    if (!pending) return;
    clearTimeout(pending.timer);
    this.requests.delete(id);
    pending.resolve(outcome);
  }

  // MARK: Tool call details (in-memory only for the open chat)

  toolDetailKey(this: AppStore, topic: string | undefined, key: string): string {
    return `${topic ?? ""}:${key}`;
  }

  /** Cached tool-call detail for the open chat: `ToolDetail`, `null` (unavailable), or `undefined` (not fetched). */
  cachedToolDetail(this: AppStore, topic: string | undefined, key: string): Wire.ToolDetail | null | undefined {
    return this.toolDetails.get(this.toolDetailKey(topic, key));
  }

  /** Clears all cached tool-call details (called when leaving or switching chats). */
  clearToolDetails(this: AppStore) {
    this.toolDetailEpoch += 1;
    this.toolDetails.clear();
    this.toolDetailInFlight.clear();
  }

  /** Fetches one tool call's full input/output on demand and caches the reply in memory for the open chat. */
  fetchToolDetail(this: AppStore, topic: string | undefined, key: string): Promise<Wire.ToolDetail | null> {
    const cacheKey = this.toolDetailKey(topic, key);
    const pending = this.toolDetailInFlight.get(cacheKey);
    if (pending) return pending;
    const epoch = this.toolDetailEpoch;
    const fields: Record<string, unknown> = { type: "tool_detail", key };
    if (topic !== undefined) fields.topic = topic;
    const promise = this.request(fields, 15).then((outcome) => {
      if (this.toolDetailInFlight.get(cacheKey) === promise) this.toolDetailInFlight.delete(cacheKey);
      if (outcome.kind !== "done") return null;
      const result = outcome.value as Wire.ToolDetailResult;
      const detail = result.detail ?? null;
      if (epoch === this.toolDetailEpoch) this.toolDetails.set(cacheKey, detail);
      return detail;
    });
    this.toolDetailInFlight.set(cacheKey, promise);
    return promise;
  }

  /** An agent's background jobs now, and `job` in full; nothing of it is kept. */
  async fetchAgentJobs(this: AppStore, topic: string, job?: string): Promise<JobsAnswer> {
    const outcome = await this.request({ type: "agent_jobs", topic, ...(job ? { job } : {}) }, 15);
    return outcome.kind === "done" ? { jobs: (outcome.value as Wire.AgentJobsResult).jobs } : { failed: outcome.message };
  }

  // MARK: Narration and voice mode

  /** Reads text with the server's voice, handing each piece to `part` as it arrives with the server's estimate of the whole reading's seconds; resolves with their number once all came. */
  async narrate(this: AppStore, text: string, part: (index: number, audio: Blob, length?: number) => void): Promise<number | undefined> {
    if (!this.state.narration) return undefined;
    // The server bounds a reading itself; long ones take minutes.
    const outcome = await this.request({ type: "narrate", text }, 300, (p) => part(p.index, base64ToBlob(p.data, p.mime), p.length));
    if (outcome.kind !== "done") return undefined;
    const parts = (outcome.value as { parts?: unknown }).parts;
    return typeof parts === "number" ? parts : undefined;
  }

  /** What a voice note says, as the server transcribes it without sending it anywhere; undefined when it could not. */
  async transcribe(this: AppStore, note: VoiceNote): Promise<string | undefined> {
    if (!this.state.transcription) return undefined;
    const voice = { mime: note.mime, data: await blobToBase64(note.data) };
    const outcome = await this.request({ type: "transcribe", voice }, 60);
    if (outcome.kind !== "done") return undefined;
    const text = (outcome.value as { text?: unknown } | null)?.text;
    return typeof text === "string" ? text : undefined;
  }

  /**
   * Why the microphone stays off: the agent's conversation can't go on, or its host, sandbox or share is out of reach.
   * The root chat always hears: talking there starts the Master.
   */
  unheard(this: AppStore, topic?: string): string | undefined {
    const info = topic === undefined ? undefined : this.state.topics[topic];
    return info && (info.ended || outOfReach(info, this.endpoints)) ? `${chat.displayName(this.state, topic)} can't hear you now` : undefined;
  }

  startVoiceMode(this: AppStore, topic?: string, options?: VoiceOptions) {
    this.forgetAsked();
    const unheard = this.unheard(topic);
    if (unheard) return this.showToast(unheard, true);
    if (this.voiceConversation && !options) return this.startVoiceCall(topic);
    // Without transcription nothing said reaches an agent.
    if (!this.state.transcription) return this.showToast(this.state.transcriptionAway ?? "Voice is off: Vendetta has no transcription set up.", true);
    // Talking to one agent ends the open line and leaves its screen.
    if (this.command && !options) this.leaveCommand();
    this.voiceMode?.end();
    const mode = new VoiceMode(
      topic,
      {
        sendVoice: (t, note) => this.sendVoice(t, note),
        sendText: (t, text) => this.send(text, t),
        state: () => this.state,
        // Command mode's line says it itself.
        toast: (text, error) => void (this.command || this.showToast(text, error)),
      },
      this.speaker,
      new VadListener(),
      options,
    );
    mode.onChange = () => this.changed();
    this.voiceMode = mode;
    mode.start();
    this.changed();
  }

  endVoiceMode(this: AppStore) {
    this.forgetAsked();
    this.voiceMode?.end();
    this.voiceMode = undefined;
    this.voiceCall?.stop();
    this.voiceCall = undefined;
    this.changed();
  }

  /** A voice call about `topic`'s agent, the Master's when it is the Master's chat. */
  startVoiceCall(this: AppStore, topic?: string) {
    if (this.command) this.leaveCommand();
    this.voiceMode?.end();
    this.voiceMode = undefined;
    this.speaker.stop();
    this.voiceCall?.stop();
    const host = {
      request: (fields: Record<string, unknown>) => this.request(fields, 20),
      send: (frame: unknown) => this.sendFrame(frame),
      toast: (text: string, error?: boolean) => this.showToast(text, error),
      ended: (ended: VoiceCall) => {
        if (this.voiceCall !== ended) return;
        this.voiceCall = undefined;
        this.changed();
      },
    };
    const call = new VoiceCall(topic && topic !== this.masterTopic ? topic : undefined, host, this.voiceTransports);
    call.onChange = () => this.changed();
    this.voiceCall = call;
    void call.start();
    this.changed();
  }

  /** The chat the call is about: the Master's for the Master. */
  get voiceCallTopic(): string | undefined {
    const self = this as unknown as AppStore;
    return self.voiceCall ? (self.voiceCall.topic ?? self.masterTopic) : undefined;
  }

  // MARK: Command mode

  /** Goes to the Command screen, whose line to the Master opens once it can (`startAsked`). */
  enterCommand(this: AppStore) {
    if (this.route.kind !== "command") return this.show({ kind: "command" });
    if (this.command || this.asked?.command) return;
    // Pairing comes first, and leads to the start.
    if (!this.hasCredentials) return this.leaveCommand();
    this.ask({ command: true });
  }

  /** Opens the line to the Master: listening, and reading what arrives. */
  openLine(this: AppStore) {
    this.forgetAsked();
    const master = this.masterTopic;
    if (!master) {
      this.showToast("Command mode needs the Master running.", true);
      return this.show({ kind: "home" }, true);
    }
    const refused = this.state.transcription ? this.unheard(master) : (this.state.transcriptionAway ?? "Command mode needs voice: Vendetta has no transcription set up.");
    if (refused) {
      this.showToast(refused, true);
      return this.show({ kind: "topic", topic: master }, true);
    }
    this.command = { since: Date.now() };
    this.sendFrame(commandFrame(true));
    const line = new CommandLine({
      state: () => this.state,
      away: () => awayHosts(this.state, this.endpoints),
      voice: () => this.voiceMode,
      lookingAt: () => this.command?.lookingAt,
      press: (button, message) => this.press(button, message),
      stopMaster: () => {
        if (this.masterTopic) void this.interruptAgent(this.masterTopic);
      },
      masterRunning: () => !!this.masterTopic && this.state.topics[this.masterTopic]?.state === "running",
      leave: () => this.leaveCommand(),
      changed: () => this.changed(),
    });
    this.commandLine = line;
    this.startVoiceMode(master, {
      continuous: true,
      earcon,
      narrows: true,
      bargeIn: true,
      overhear: true,
      words: line.words,
      transcribe: (note) => this.transcribe(note),
      intercept: (text, turn) => line.intercept(text, turn),
      onSpeech: (turn) => line.speechBegan(turn),
      onPhase: (phase) => line.onPhase(phase),
      onRead: (id, heard) => line.onRead(id, heard),
    });
    line.start();
    this.sendPresence();
    this.changed();
  }

  /** Ends the line, open or not yet, and goes from the Command screen back to where the owner was, or to `to`. */
  leaveCommand(this: AppStore, to?: Route) {
    this.closeLine();
    if (this.route.kind === "command") this.show(this.backFromCommand(to), true);
    this.changed();
  }

  /** Ends the line, open or not yet; its screen stays. */
  closeLine(this: AppStore) {
    this.forgetAsked();
    if (!this.command) return;
    this.command = undefined;
    this.commandLine?.close();
    this.commandLine = undefined;
    this.sendFrame(commandFrame(false));
    this.voiceMode?.end();
    this.voiceMode = undefined;
  }

  /** Where the Command screen leads back to: `to`, else where the owner was; the start when that chat is gone. */
  backFromCommand(this: AppStore, to?: Route): Route {
    const back = to ?? this.commandFrom ?? { kind: "home" };
    this.commandFrom = undefined;
    return back.kind === "topic" && back.topic && !this.state.topics[back.topic] ? { kind: "home" } : back;
  }

  /** The agent open beside the Master, or none: the Master is told whom "it" means. */
  lookAt(this: AppStore, topic?: string) {
    if (!this.command || this.command.lookingAt === topic) return;
    this.command = { ...this.command, lookingAt: topic };
    this.sendCommand();
    this.sendPresence();
    if (topic) this.markRead(topic);
    this.changed();
  }

  /** Command mode is on, looking at this very chat: by the key only it has, not the hash its session's copies share. */
  sendCommand(this: AppStore) {
    const chat = this.command?.lookingAt ? this.state.topics[this.command.lookingAt] : undefined;
    this.sendFrame(commandFrame(true, chat?.fleetKey ?? chat?.conversation));
  }

  /** The chat a conversation hash names: the one a message's `refs` give, else one another reference gave. */
  topicOfHash(this: AppStore, hash: string, refs?: Ref[]): string | undefined {
    return chat.referenceTopic(this.state, hash, refs);
  }

  /** Master's chat: the newest live Master topic. */
  get masterTopic(): string | undefined {
    const self = this as unknown as AppStore;
    return chat.tree(self.state).master?.id;
  }

  // MARK: Queue

  /** One change to a chat's queue; the server's `queue` event updates the view. */
  async queue(this: AppStore, action: string, topic: string, fields: { id?: string; text?: string; index?: number; mentions?: MentionRef[] } = {}): Promise<boolean> {
    const outcome = await this.request({ type: "queue", action, topic, ...fields });
    if (outcome.kind === "done") return true;
    this.showToast(outcome.message, true);
    return false;
  }

  /** Queues a chat's draft for after the turn. It stays the draft until the server took it, and past that where the owner changed it since. */
  async queueDraft(this: AppStore, topic: string, mentions: MentionRef[]) {
    const text = this.draft(topic).trim();
    if (!text || this.queueing.has(topic)) return;
    this.queueing = new Set(this.queueing).add(topic);
    this.changed();
    const taken = await this.queue("add", topic, { text, mentions });
    this.queueing = new Set([...this.queueing].filter((id) => id !== topic));
    if (taken && this.draft(topic).trim() === text) this.replaceDraft("", topic);
    this.changed();
  }
}
