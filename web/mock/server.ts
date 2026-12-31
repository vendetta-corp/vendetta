// A scripted app endpoint that speaks docs/app-protocol.md, for developing and
// testing the web client without touching real agents.
//   bun mock/server.ts [--port 8797]  (--port 0: any free port, named in the first line it prints)
// Pair with code MOCKMOCKMOCKMOCKMOCK, or reuse token "mock-token".
// MOCK_DEMO=1 replaces the test fixtures with the demo world in the README's
// screenshots; add MOCK_QUIET=1 so its running agents keep running.
// MOCK_RUN=1 adds a plan and a run of tool calls to the demo's running chat (t1), and in-between work before a final reply to t4.
// MOCK_SHARING=1 (or GET /sharing?on) adds people and shares (mock/sharing.ts).

const portArg = process.argv.indexOf("--port");
const port = portArg >= 0 ? Number(process.argv[portArg + 1]) : 8797;
const TOKEN = "mock-token";
const CODE = "MOCKMOCKMOCKMOCKMOCK";

import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { custom } from "./custom";
import { handlePush, pushFrames, pushRoute } from "./push";
import { mediaResult, resetMedia, serveMedia } from "./media";
import { deaf, hear, linkRequest, refused, resetLink, silent } from "./link";
import { lostRequest, repeated, resetLedger, tellLost } from "./ledger";
import { RUN, VM, WORKER, coordinatorDown, demoHosts, fleetFields, fleetRequest, handleWorkers, renumbered, resetFleet, runNamed, workerOf } from "./fleet";
import { type J, WEB_BASE, newId, sockets } from "./base";
import { emit, epoch, followed, later, log, out, restartLog, seq, setState, setSubagents, setTools, snapshot, windowing } from "./engine";
import { resetStarts, setScript } from "./start";
import { autoPlaces, fleetChats, fleetWorkers, offerRuns, projectSet, recordNamed, resetProjects, setBranches, setWorktreeChats } from "./projects";
import { INITIAL_STARTED_BY, INITIAL_TODOS, demoSubagents, startedBy, todos, add, addLive, audioReply, blobs, connections, delays, deletedHistory, demoWorld, drafts, drops, dropOnce, failures, features, groups, HARNESSES, initial, INITIAL_FEATURES, INITIAL_KEPT, INITIAL_PROJECT_FILES, ephemeral, INITIAL_STOPPED, INITIAL_TEAM_CHOICES, kept, launches, sandboxes, marks, PROJECTS, messages, pageBlob, pageStates, projectFiles, queues, resumed, sentPhotos, setEmpty, setMasterInHistory, setPicturesWithheld, setUnanswerable, setSchedulerRunning, setSchedules, setTasks, sharing, stoppedMs, activeMs, subtitled, tasks, tasksZone, teamChoices, teamChoiceSets, teamUpdates, agentChoices, agentChoiceSets, managerSets, hiddenManagers, deleteRequests, topics, videoReply, voices } from "./world";
import { ask, askable } from "./questions";
import { handleSchedule, handleTask } from "./schedules";
import { choiceChanged, handleAgents, loginsOf, runsOn } from "./agents";
import { clearColors } from "./colors";
import { handleFetch, handleGetMessage, handleNarrate, handleOlder, olderDelay, olderRequests, handlePress, handleQueue, handleRead, handleSend, receipt, releaseTurns, resetTurns, turnHold } from "./chat";
import { handlePage, handleTimer, pageStateRoute, watches } from "./pages";
import { handlePins, pinnedField, resetPins, setPins } from "./pins";
import { computeList, listField, resetList, setList } from "./list";
import { commandApproval, commandFeed, commandLog, handleCommand, handleTranscribe, resetCommand, transcribed, transcripts } from "./command";
import { handleUi, resetUi, sendUi, uiRoute } from "./ui";
import { secretCardRoute } from "./secrets";
import { progressRoute, resetProgress } from "./progress";
import { liveEditsRoute, resetLiveEdits } from "./live_edits";
import { demoJobs, handleAgentJobs, jobsRoute, resetJobs } from "./jobs";
import { handleToolDetail, resetToolDetails, toolDetailsRoute } from "./tool_details";
import { elevenLabsClose, elevenLabsMessage, elevenLabsOpen, handleVoice, resetVoice, voiceDropped, voiceRoute, voiceUpgrade } from "./voice";
import { crowdedRoute } from "./rows";
import { arrangeChanges, demoChanges } from "./diff";
import { groupsRoute, resetGroups } from "./groups";
import { handleLog, logRoute, resetLog } from "./log";
import { handleUploadCancel, handleUploadChunk, handleUploadStart, resetUploads, uploadsRoute } from "./uploads";
function emptyWorld() {
  reset();
  setEmpty(true);
  groups.length = 0;
  for (const k of Object.keys(topics)) delete topics[k];
  messages.length = 0;
  setTasks([]);
  setSchedules([]);
  projectFiles.length = 0;
  delete features.admin;
  delete (features as J).personal_hub;
  sharing.installEmpty();
  for (const ws of sockets) ws.close();
}
/** Each running timer's ring, by alert id, for `/ring`. */
const ringers = new Map<string, () => void>();

function reset() {
  ringers.clear();
  Object.assign(windowing, { size: 0, unsent: "" });
  Object.assign(olderDelay, { ms: 0, hold: false, held: [] });
  olderRequests.length = 0;
  setEmpty(false);
  resetProgress();
  resetLiveEdits();
  marks.reset();
  launches.length = 0;
  resetProjects(PROJECTS);
  resetStarts();
  resetMedia();
  resetUploads();
  resetLog();
  teamChoiceSets.length = 0;
  teamUpdates.global = false;
  teamUpdates.overrides.clear();
  for (const t of Object.values(topics)) delete t.team_updates;
  agentChoiceSets.length = 0;
  for (const k of Object.keys(loginsOf)) delete loginsOf[k];
  for (const k of Object.keys(agentChoices)) delete agentChoices[k];
  managerSets.length = 0;
  deleteRequests.length = 0;
  for (const k of Object.keys(hiddenManagers)) delete hiddenManagers[k];
  for (const k of Object.keys(teamChoices)) delete teamChoices[k];
  Object.assign(teamChoices, structuredClone(INITIAL_TEAM_CHOICES));
  groups.splice(0, groups.length, ...structuredClone(initial.groups));
  for (const k of Object.keys(topics)) delete topics[k];
  Object.assign(topics, structuredClone(initial.topics));
  for (const k of Object.keys(sandboxes)) delete sandboxes[k];
  Object.assign(sandboxes, structuredClone(initial.sandboxes));
  messages.splice(0, messages.length, ...structuredClone(initial.messages));
  for (const k of Object.keys(drafts)) delete drafts[k];
  Object.assign(drafts, structuredClone(initial.drafts));
  for (const k of Object.keys(blobs)) delete blobs[k];
  Object.assign(blobs, structuredClone(initial.blobs));
  for (const k of Object.keys(queues)) delete queues[k];
  resetTurns();
  for (const k of Object.keys(pageStates)) delete pageStates[k];
  watches.length = 0;
  resetPins();
  resetList();
  setTasks(structuredClone(initial.tasks));
  setSchedules(structuredClone(initial.schedules));
  projectFiles.splice(0, projectFiles.length, ...structuredClone(INITIAL_PROJECT_FILES));
  setSchedulerRunning(true);
  for (const k of Object.keys(delays)) delete delays[k];
  for (const k of Object.keys(failures)) delete failures[k];
  voices.length = 0;
  sentPhotos.length = 0;
  pushFrames.length = 0;
  for (const k of Object.keys(features)) delete features[k];
  Object.assign(features, INITIAL_FEATURES);
  sharing.install();
  connections.reset();
  drops.clear();
  resetLedger();
  for (const k of Object.keys(resumed)) delete resumed[k];
  deletedHistory.clear();
  setMasterInHistory(false);
  setUnanswerable(null);
  setPicturesWithheld(false);
  kept.clear();
  ephemeral.clear();
  for (const key of INITIAL_KEPT) kept.add(key);
  for (const k of Object.keys(stoppedMs)) delete stoppedMs[k];
  Object.assign(stoppedMs, INITIAL_STOPPED);
  for (const k of Object.keys(activeMs)) delete activeMs[k];
  clearColors();
  for (const k of Object.keys(todos)) delete todos[k];
  Object.assign(todos, structuredClone(INITIAL_TODOS));
  for (const k of Object.keys(startedBy)) delete startedBy[k];
  Object.assign(startedBy, INITIAL_STARTED_BY);
  resetUi();
  resetCommand();
  resetVoice();
  resetGroups();
  restartLog();
  for (const ws of sockets) ws.close();
}

function handle(ws: any, frame: J) {
  if (handlePush(frame, (text) => out(ws, text))) return;
  if (handlePins(ws, frame)) return;
  if (sharing.handle(ws, frame)) return;
  if (handleUi(ws, frame)) return;
  if (handleVoice(ws, frame)) return;
  switch (frame.type) {
    case "ping":
      return out(ws, JSON.stringify({ type: "pong" }));
    case "get_message":
      return handleGetMessage(ws, frame);
    case "older":
      return handleOlder(ws, frame);
    case "upload_start":
      return handleUploadStart(ws, frame);
    case "upload_chunk":
      return handleUploadChunk(ws, frame);
    case "upload_cancel":
      return handleUploadCancel(frame);
    case "send":
      return handleSend(ws, frame);
    case "press":
      return handlePress(ws, frame);
    case "read":
      return handleRead(frame);
    case "fetch":
      return handleFetch(ws, frame);
    case "media":
      return out(ws, JSON.stringify(mediaResult(frame)));
    case "presence":
      return;
    case "live_diffs":
      ws.data.liveDiffs = frame.on !== false;
      return;
    case "live_text":
      return;
    case "tool_detail":
      return handleToolDetail(ws, frame);
    case "agent_jobs":
      return handleAgentJobs(ws, frame);
    case "tasks":
      return setTimeout(() => out(ws, JSON.stringify({ type: "tasks", available: true, tasks: tasks.filter((t) => t.status !== "done" && t.status !== "canceled"), timezone: tasksZone, as_of: new Date().toISOString(), pending: 1 })), 300);
    case "task":
      return handleTask(ws, frame);
    case "schedule":
      return handleSchedule(ws, frame);
    case "queue":
      return handleQueue(ws, frame);
    case "page":
      return handlePage(ws, frame);
    case "timer":
      return handleTimer(ws, frame);
    case "narrate":
      return handleNarrate(ws, frame);
    case "transcribe":
      return handleTranscribe(ws, frame);
    case "agents":
      return handleAgents(ws, frame);
    case "command":
      return handleCommand(ws, frame);
    case "log":
      return handleLog(ws, frame);
    case "workers":
      return handleWorkers(frame, (value) => out(ws, JSON.stringify(value)), !!features.admin);
    default:
      return out(ws, JSON.stringify({ type: "error", code: "request", request: frame.type, id: frame.request ?? null, message: "Unsupported request" }));
  }
}

resetProjects(PROJECTS);
// The demo's projects are its groups.
if (process.env.MOCK_DEMO) {
  demoWorld();
  arrangeChanges(demoChanges());
  // The release lead stays first in atlas-api, whatever its agents do.
  setPins({ agents: ["t8"] });
  resetProjects(groups.filter((g) => g.name !== "Chats").map((g) => ({ name: g.name, cwd: `/home/me/projects/${g.name}` })));
  // Where they work: two on the Mac, the database rehearsal in a sandbox, most on a branch of their own.
  demoHosts("mac-mini");
  for (const topic of Object.values(topics)) topic.worker = { ...(["t3", "t5"].includes(topic.id) ? VM : WORKER) };
  Object.assign(sandboxes, { t6: { name: "pg-rehearsal", state: "running" } });
  setBranches({ t1: "fix-flaky-auth", t2: "rate-limit", t3: "checkout-v2", t5: "react-19", t6: "postgres-17" });
  setSubagents("t5", [
    { id: "sa-refs", description: "Find every forwardRef left", status: "running", kind: "Explore", started_ms: Date.now() - 70_000, tools: [{ name: "Grep", detail: "forwardRef in src" }] },
    { id: "sa-tests", description: "Run the browser tests", status: "running", kind: "general-purpose", started_ms: Date.now() - 40_000, tools: [{ name: "Bash", detail: "pnpm test:browser" }] },
  ]);
}
// MOCK_RUN=1 gives the demo's running chat (t1) a plan and a run of tool calls, for the plan bar, the Plan tab and folded runs.
if (process.env.MOCK_RUN) {
  progressRoute(new URL("http://mock/progress?topic=t1&plan=1"));
  toolDetailsRoute(new URL("http://mock/tool-parts?topic=t1&extra=1"));
  topics.t1.permission_mode = "acceptEdits";
  // A finished turn in "Review open PRs" (t4): in-between work before its final reply, for Reply mode.
  const minute = 60_000;
  const at = Date.now();
  add({ topic: "t4", from: "agent", ts: at - 94 * minute, text: "Listing the open PRs first.\n\n⏺ Bash(gh pr list --state open)", format: "progress" });
  add({ topic: "t4", from: "agent", ts: at - 93 * minute, text: "Reading the two that touch auth.\n\n⏺ Read(src/auth/lease.rs)\n⏺ Read(src/auth/session.rs)", format: "progress" });
  // The final reply comes after the work: it is added again, so its id follows theirs.
  const at4 = messages.findIndex((m) => m.topic === "t4" && String(m.text).includes("reviewed the four"));
  const [reply] = messages.splice(at4, 1);
  const { id: _id, ...rest } = reply;
  add(rest);
}
if (process.env.MOCK_WORLD) {
  const arrange = (await import(resolve(process.env.MOCK_WORLD))).default;
  await arrange({ custom, world: await import("./world"), engine: await import("./engine"), questions: await import("./questions"), media: await import("./media"), subs: await import("./subs"), diff: await import("./diff"), base: await import("./base"), load: (name: string) => import(`./${name}.ts`) });
  // The world's projects are its groups.
  resetProjects(groups.filter((g) => g.name !== "Chats").map((g) => ({ name: g.name, cwd: `/home/me/projects/${g.name}` })));
}

const served = Bun.serve<J>({
  port,
  hostname: "127.0.0.1",
  fetch(request, server) {
    if (new URL(request.url).pathname === "/reset") {
      // A test that wants the sharing world turns it on after this, so one never leaks into the next.
      sharing.off();
      reset();
      resetLink();
      resetFleet();
      setBranches({});
      resetLiveEdits();
      resetToolDetails();
      resetJobs();
      return new Response("reset");
    }
    const url = new URL(request.url);
    if (url.pathname === "/empty") {
      emptyWorld();
      resetLink();
      return new Response("empty");
    }
    if (url.pathname === "/fixture") {
      // `?name=NAME`: a person's chats as the server built them (mock/fixtures/NAME.json: its snapshot's
      // `groups`, `topics`, and `list`), on a fresh instance of theirs, the list sent as given.
      const name = url.searchParams.get("name") ?? "";
      if (!/^[a-z-]+$/.test(name)) return new Response("name", { status: 400 });
      const fixture = JSON.parse(readFileSync(new URL(`./fixtures/${name}.json`, import.meta.url), "utf8")) as J;
      emptyWorld();
      groups.push(...(fixture.groups as typeof groups));
      for (const topic of fixture.topics as J[]) topics[topic.id] = { provider: null, ...topic };
      setList(fixture.list);
      resetLink();
      return new Response("fixture");
    }
    if (url.pathname === "/list") {
      // The chat list the server sends. `?set=JSON` (`{master?, sections}`) sends that list as given, whatever
      // the world says, so a test can show an order no client sort would make; `?computed` the world's again.
      const given = url.searchParams.get("set");
      if (given !== null) return setList(JSON.parse(given)), new Response("list");
      if (url.searchParams.has("computed")) return setList(undefined), new Response("list");
      return Response.json(computeList());
    }
    if (url.pathname === "/pinned") {
      // The owner's pins as the worker keeps them; a POST changes them elsewhere: `{agents?, projects?}`,
      // each list whole, and every device gets the `pinned` event.
      if (request.method !== "POST") return Response.json(pinnedField().pinned);
      return request.json().then((next: { agents?: string[]; projects?: string[] }) => (setPins(next), new Response("pinned")));
    }
    if (url.pathname === "/group") {
      // A project the server still lists whose chats are all gone, as auto-delete leaves one.
      const name = url.searchParams.get("name") ?? "";
      const group = { id: `g-${name}`, name };
      groups.push(group);
      emit({ type: "group", group });
      return Response.json(group);
    }
    if (url.pathname === "/default-place") {
      // A project's default place, as project_set sets it.
      const record = recordNamed(url.searchParams.get("project") ?? "");
      const set = record ? projectSet({ id: record.id, default_place: url.searchParams.get("place") }) : { error: "no such project" };
      return set.error ? new Response(set.error, { status: 400 }) : new Response("set");
    }
    if (url.pathname === "/login") {
      // The login a chat's agent runs on.
      runsOn(url.searchParams.get("topic")!, url.searchParams.get("provider") ?? "claude", url.searchParams.get("source")!);
      return new Response("login");
    }
    if (url.pathname === "/on-workers") {
      // A coordinator's: acme-art.shop's Checkout copy runs on worker vm, in vm's own
      // acme-art.shop, a second project of that name, and every other chat on desk, as a
      // fleet's endpoint names its own; the next snapshot says so.
      for (const topic of Object.values(topics)) topic.worker ??= { ...WORKER };
      topics.t4.worker = { ...VM };
      groups.push({ id: "g-shop-vm", name: "acme-art.shop" });
      topics.t4.group = "g-shop-vm";
      // `vm=t2,t3`: these chats run on vm too, in their own projects.
      for (const id of (url.searchParams.get("vm") ?? "").split(",").filter(Boolean)) topics[id].worker = { ...VM };
      return new Response("on-workers");
    }
    if (url.pathname === "/auto-places") {
      autoPlaces();
      return new Response("auto-places");
    }
    if (url.pathname === "/chats-places") {
      fleetChats();
      return new Response("chats-places");
    }
    if (url.pathname === "/fleet-places") {
      fleetWorkers();
      return new Response("fleet-places");
    }
    if (url.pathname === "/runs") {
      for (const topic of Object.values(topics)) topic.worker ??= { ...WORKER };
      topics.t2.worker = runNamed(RUN.name);
      offerRuns(url.searchParams.get("reason") ?? "me/peak-coach has no .github/workflows/vendetta.yml on its default branch, main");
      return new Response("runs");
    }
    if (url.pathname === "/checkouts") {
      // Some of vendetta's chats work in its worktree: the next snapshot says so.
      setWorktreeChats(true);
      return new Response("checkouts");
    }
    if (url.pathname === "/pictures-withheld") {
      setPicturesWithheld(url.searchParams.get("on") !== "0");
      return new Response("pictures-withheld");
    }
    if (url.pathname === "/unanswerable") {
      setUnanswerable(url.searchParams.get("reason") ?? "closed");
      return new Response("unanswerable");
    }
    if (url.pathname === "/master-history") {
      setMasterInHistory(true);
      return new Response("listed");
    }
    if (url.pathname.startsWith("/beat/")) {
      // A moment of MOCK_WORLD's world, by name.
      const beat = custom.beats[url.pathname.slice(6)];
      if (!beat) return new Response("no such beat", { status: 404 });
      return request.text().then(async (body) => Response.json((await beat(url.searchParams, body)) ?? null));
    }
    const ui = uiRoute(url);
    if (ui) return ui;
    const voice = voiceRoute(request, url) ?? voiceUpgrade(request, server);
    if (voice || url.pathname.startsWith("/elevenlabs/")) return voice;
    const provided = connections.route(url);
    if (provided) return provided;
    const marked = marks.route(url);
    if (marked) return marked;
    const planned = progressRoute(url);
    if (planned) return planned;
    const shared = sharing.route(url, () => {
      reset();
      resetLink();
    });
    if (shared) return shared;
    // A file edited since the owner was shown it: trusting or approving with the old hash is refused.
    if (url.pathname === "/project-file") {
      const file = projectFiles.find((f) => f.folder === url.searchParams.get("folder"));
      if (file) file.hash = url.searchParams.get("hash") ?? `${file.hash}+`;
      return new Response(file ? "ok" : "unknown folder", { status: file ? 200 : 404 });
    }
    // The projects' files as the server's next event lists them: none, or all again.
    if (url.pathname === "/project-files") {
      emit({ type: "project_files", files: url.searchParams.has("none") ? [] : projectFiles });
      return new Response("ok");
    }
    if (url.pathname === "/old-master") {
      // An older Master chat whose agent exited, its ID first in order.
      const current = topics.master;
      delete topics.master;
      topics.m0 = { id: "m0", title: "Master", state: "exited", master: true, read: "0", created_ms: Date.now() - 900 * 60_000 };
      topics.master = current;
      return new Response("added");
    }
    if (url.pathname === "/deletes") {
      // Every `delete` request that went ahead, in order.
      return Response.json(deleteRequests);
    }
    if (url.pathname === "/managers") {
      // Every `managers` request's arguments, in order.
      return Response.json(managerSets);
    }
    if (url.pathname === "/hidden-manager") {
      // A link only the server knows: `manager` manages `member` through an agent without a chat here.
      const member = url.searchParams.get("member")!;
      (hiddenManagers[member] ??= []).push(url.searchParams.get("manager")!);
      return new Response("added");
    }
    if (url.pathname === "/headless") {
      // The chat's agent runs without a terminal.
      const topic = topics[url.searchParams.get("topic") ?? ""];
      if (!topic) return new Response("no such topic", { status: 404 });
      topic.headless = true;
      emit({ type: "topic", topic });
      return new Response("headless");
    }
    if (url.pathname === "/live" && request.method === "POST") {
      // A live message (`{message}`), an edit of one by ID (`{edit}`, its fields replaced), or a chat's
      // pinned pages (`{topic, pins}`), as the router sends them.
      return request.json().then((body: { message?: J; edit?: J; topic?: string; pins?: J[] }) => {
        if (body.topic && body.pins) {
          if (!topics[body.topic]) return new Response("no such topic", { status: 404 });
          if (body.pins.length) topics[body.topic].pins = body.pins;
          else delete topics[body.topic].pins;
          emit({ type: "topic", topic: topics[body.topic] });
          return new Response("pinned");
        }
        if (body.message) {
          const message = add({ from: "agent", ts: Date.now(), format: "plain", ...body.message });
          emit({ type: "message", message });
          return new Response(message.id);
        }
        const message = messages.find((m) => m.id === body.edit?.id);
        if (!message) return new Response("no such message", { status: 404 });
        Object.assign(message, body.edit, { edited: Date.now() });
        emit({ type: "edit", message });
        return new Response(message.id);
      });
    }
    if (url.pathname === "/topics") {
      // More agents in one project, as if started elsewhere.
      const group = url.searchParams.get("group") ?? "g-shop";
      for (let i = 0; i < Number(url.searchParams.get("n") ?? 1); i++) {
        const id = "t" + newId();
        topics[id] = { id, title: `Extra agent ${i + 1}`, state: "idle", group, master: false, read: "0", created_ms: Date.now() - i * 1000 };
        emit({ type: "topic", topic: topics[id] });
      }
      return new Response("added");
    }
    if (url.pathname === "/launches") {
      // The arguments of every agent the mock started, in order.
      return Response.json(launches);
    }
    if (url.pathname === "/agent-choices") {
      // The `set_choice` arguments the mock took, in order.
      return Response.json(agentChoiceSets);
    }
    // The server says a chat's model or effort changed.
    if (url.pathname === "/choice") {
      choiceChanged(url.searchParams.get("topic")!);
      return new Response("ok");
    }
    if (url.pathname === "/team-choices") {
      // The `set_team_choice` arguments the mock took, in order.
      return Response.json(teamChoiceSets);
    }
    if (url.pathname === "/missed") {
      // A reply the client never received, as if its event were lost.
      add({ topic: url.searchParams.get("topic"), from: "agent", ts: Date.now(), text: url.searchParams.get("text") ?? "Missed reply" });
      return new Response("added");
    }
    const secretCard = secretCardRoute(url);
    if (secretCard) return secretCard;
    const liveEdits = liveEditsRoute(url);
    if (liveEdits) return liveEdits;
    const jobs = jobsRoute(url);
    if (jobs) return jobs;
    const toolDetails = toolDetailsRoute(url);
    if (toolDetails) return toolDetails;
    if (url.pathname === "/command-feed") return new Response(commandFeed());
    if (url.pathname === "/command-log") return Response.json(commandLog);
    if (url.pathname === "/transcripts") {
      transcripts.push(...url.searchParams.getAll("text"));
      return new Response("queued");
    }
    if (url.pathname === "/transcribe-log") return Response.json(transcribed);
    if (url.pathname === "/command-approval") return new Response(commandApproval(url.searchParams.get("topic") ?? "t4", url.searchParams.get("call") ?? undefined));
    if (url.pathname === "/alert") {
      // An agent's alert falls due: `age` ms after it was raised, as a live event, or with `quiet` only in the next snapshot.
      // An empty `topic` is the root chat, where `origin_kind` and `origin_name` name what sounded it.
      const topic = url.searchParams.get("topic") ?? "t4";
      const originKind = url.searchParams.get("origin_kind");
      const message = add({
        ...(topic ? { topic } : {}),
        from: "agent",
        ts: Date.now() - Number(url.searchParams.get("age") ?? 0),
        text: url.searchParams.get("text") ?? "Time for the next set",
        format: "plain",
        alert: url.searchParams.get("sound") ?? "ping",
        ...(originKind ? { origin: { kind: originKind, name: url.searchParams.get("origin_name") ?? undefined } } : {}),
      });
      if (!url.searchParams.has("quiet")) emit({ type: "message", message });
      return new Response(message.id);
    }
    if (url.pathname === "/timer") {
      // An agent's timer: it counts down `seconds` and rings with `sound`, unless cancelled; `done` and `quiet` add one
      // that already rang, only in the next snapshot.
      const topic = url.searchParams.get("topic") ?? "t4";
      const seconds = Number(url.searchParams.get("seconds") ?? 5);
      const sound = url.searchParams.get("sound") ?? "chime";
      const id = "alert-" + newId();
      const endsMs = Date.now() + seconds * 1000;
      if (url.searchParams.has("done")) {
        add({ topic, from: "agent", ts: Date.now() - 120_000, text: url.searchParams.get("text") ?? "Rest is over", format: "plain", alert: sound, timer: { id, ends_ms: Date.now() - 1000, state: "done" } });
        return new Response(id);
      }
      const message = add({ topic, from: "agent", ts: Date.now(), text: url.searchParams.get("text") ?? "Rest", format: "plain", timer: { id, ends_ms: endsMs, state: "running" } });
      emit({ type: "message", message });
      const ring = () => {
        if (message.timer.state !== "running") return;
        message.timer = { ...message.timer, state: "done" };
        message.alert = sound;
        message.edited = Date.now();
        emit({ type: "edit", message });
      };
      ringers.set(id, ring);
      later(ring, seconds * 1000);
      return new Response(id);
    }
    if (url.pathname === "/ring") {
      // A running timer rings now, as if its time were up: tests wait on its state, not the clock.
      const ring = ringers.get(url.searchParams.get("id") ?? "");
      if (!ring) return new Response("no such timer", { status: 404 });
      ring();
      return new Response("rang");
    }
    if (url.pathname === "/page" && request.method === "POST") {
      // An agent's reply carrying a page: the request's body is its HTML, `name` its file.
      return request.text().then((html) => {
        const page = pageBlob(html, url.searchParams.get("name") ?? "2026-10-31-test-page.html");
        emit({ type: "message", message: add({ topic: url.searchParams.get("topic") ?? "t4", from: "agent", ts: Date.now(), text: url.searchParams.get("text") ?? "Here is a page.", blobs: [page] }) });
        return new Response(page.id);
      });
    }
    if (url.pathname === "/page-state" || url.pathname === "/page-watches") return pageStateRoute(request, url).then((r) => r ?? new Response("no", { status: 404 }));
    if (url.pathname === "/subs") {
      // An agent's video with its narration and on-screen text, as a live event.
      const message = add({ topic: url.searchParams.get("topic") ?? "t4", from: "agent", ts: Date.now(), kind: "video", text: "New cut", format: "plain", blob: subtitled });
      emit({ type: "message", message });
      // The video's ID.
      return new Response(subtitled.id);
    }
    if (url.pathname === "/marks") {
      // A video with its narration and on-screen tracks, then the owner's suggestions on their cues.
      const topic = url.searchParams.get("topic") ?? "t4";
      const tracks = [
        { id: "m-" + "4".repeat(32), file_name: "intro.narration.srt", role: "narration", label: "Narration", cues: 3 },
        { id: "m-" + "5".repeat(32), file_name: "intro.onscreen.vtt", role: "onscreen", label: "On-screen text", language: "en", cues: 2 },
      ];
      const video = { id: "m-" + "2".repeat(32), mime: "video/mp4", size: 5972, width: 160, height: 90, duration_ms: 12480, file_name: "intro.mp4", subtitles: tracks };
      const shown = add({ topic, from: "agent", ts: Date.now(), kind: "video", text: "", format: "plain", blob: video });
      const marks = [
        { number: 1, blob: video.id, note: "", track: tracks[0].id, cue: 3, cue_edit: "change", start_ms: 8200, end_ms: 10900, suggest: "Most never drove one." },
        { number: 2, blob: video.id, note: "too much", track: tracks[0].id, cue: 1, cue_edit: "remove", start_ms: 0, end_ms: 2500 },
        { number: 3, blob: video.id, note: "", track: tracks[0].id, cue: 3, cue_edit: "add", at_ms: 11500, suggest: "Link in bio." },
        { number: 4, blob: video.id, note: "", track: tracks[1].id, cue: 1, cue_edit: "change", start_ms: 0, end_ms: 2500, suggest: "40% OFF" },
        { number: 5, blob: video.id, note: "", track: tracks[0].id, cue: 2, start_ms: 3000, end_ms: 5400 },
      ];
      const owner = add({ topic, from: "owner", ts: Date.now(), text: "", format: "plain", reply_to: shown.id, marks, marked: [video], spoken: [{ mark: 5, transcript: "different footage under this line" }], outcome: "accepted" });
      emit({ type: "message", message: shown });
      emit({ type: "message", message: owner });
      return new Response("sent");
    }
    if (url.pathname === "/video") {
      videoReply(url.searchParams.get("topic") ?? "t5", url.searchParams.has("lone"));
      return new Response("sent");
    }
    if (url.pathname === "/audio") {
      audioReply(url.searchParams.get("topic") ?? "t4");
      return new Response("sent");
    }
    if (url.pathname === "/turn-hold") {
      // Turns started now take each step after their first only on `?go` (mock/chat.ts `turnHold`).
      if (url.searchParams.has("go")) releaseTurns();
      else turnHold.on = true;
      return Response.json({ held: turnHold.parked.length });
    }
    if (url.pathname === "/steps") {
      // In-between responses of an agent's turn, as history: each its own progress message.
      const topic = url.searchParams.get("topic") ?? "t4";
      for (let i = 0; i < Number(url.searchParams.get("n") ?? 1); i++) add({ topic, from: "agent", ts: Date.now() + i, text: `Step ${i + 1}`, format: "progress" });
      return new Response("added");
    }
    if (url.pathname === "/say") {
      // An agent's Markdown reply, as a live event; it carries the page `page`.
      const page = url.searchParams.get("page");
      const ts = Number(url.searchParams.get("ts")) || Date.now();
      const message = addLive({ topic: url.searchParams.get("topic") ?? "t4", from: "agent", ts, text: url.searchParams.get("text") ?? "", blobs: page ? [pageBlob("<p>Plan</p>", `${page}.html`)] : undefined });
      emit({ type: "message", message });
      return new Response(message.id);
    }
    if (url.pathname === "/ended") {
      // An exited chat's conversation can't continue (with `off`, it can again).
      const topic = url.searchParams.get("topic") ?? "";
      if (!topics[topic]) return new Response("no such topic", { status: 404 });
      if (url.searchParams.has("off")) delete topics[topic].ended;
      else topics[topic].ended = "This conversation can't continue: its saved conversation is gone. Delete it or start a new chat";
      emit({ type: "topic", topic: topics[topic] });
      return new Response("set");
    }
    if (url.pathname === "/deletion") {
      // The computer of a chat whose deletion waited was asked (`state=sent`), or kept it (`state=refused`, with `reason`).
      const topic = url.searchParams.get("topic") ?? "";
      if (!topics[topic]) return new Response("no such topic", { status: 404 });
      topics[topic].deletion = { state: url.searchParams.get("state"), computer: "vm", reason: url.searchParams.get("reason") ?? undefined };
      emit({ type: "topic", topic: topics[topic] });
      return new Response("set");
    }
    if (url.pathname === "/reload-pending") {
      // A chat's session waits to reload for new tools, or (with `off`) has reloaded.
      const topic = url.searchParams.get("topic") ?? "";
      if (!topics[topic]) return new Response("no such topic", { status: 404 });
      topics[topic].reload_pending = !url.searchParams.has("off");
      emit({ type: "topic", topic: topics[topic] });
      return new Response("set");
    }
    if (url.pathname === "/tools") {
      // A running agent's tool calls in flight change: `tools` is their JSON list, none when left out.
      const topic = url.searchParams.get("topic") ?? "";
      if (topics[topic]?.state !== "running") return new Response("not running", { status: 409 });
      setTools(topic, JSON.parse(url.searchParams.get("tools") ?? "[]"));
      return new Response("set");
    }
    if (url.pathname === "/subagents") {
      // A chat's working subagents change, whatever its state: `subagents` is their JSON list, none when left out;
      // `age` (ms before now, by id) sets when each started.
      const topic = url.searchParams.get("topic") ?? "";
      if (!topics[topic]) return new Response("no such topic", { status: 404 });
      const age: Record<string, number> = JSON.parse(url.searchParams.get("age") ?? "{}");
      const list: J[] = JSON.parse(url.searchParams.get("subagents") ?? "[]");
      setSubagents(topic, list.map((s) => (age[s.id] !== undefined ? { ...s, started_ms: Date.now() - age[s.id] } : s)));
      return new Response("set");
    }
    if (url.pathname === "/state") {
      // An agent changes state on its own: its chat's devices get its topic event. A limited one's
      // limit resets `resets` ms from now, when given; a running one runs only for `jobs` background
      // jobs its turn left, which ended `ended` ms ago, when given; a running turn began `started`
      // ms ago, by the worker, when given; it compacts its conversation since `compacting` ms ago, when given.
      const topic = url.searchParams.get("topic") ?? "";
      if (!topics[topic]) return new Response("no such topic", { status: 404 });
      const resets = url.searchParams.get("resets");
      const jobs = url.searchParams.get("jobs");
      const background = jobs === null ? undefined : { jobs: Number(jobs), since_ms: Date.now() - Number(url.searchParams.get("ended") ?? 0) };
      const started = url.searchParams.get("started");
      const compacting = url.searchParams.get("compacting");
      setState(topic, url.searchParams.get("state") ?? "idle", resets === null ? undefined : Date.now() + Number(resets), background, started === null ? undefined : Date.now() - Number(started), compacting === null ? undefined : Date.now() - Number(compacting));
      return new Response("changed");
    }
    if (url.pathname === "/todo") {
      // A live agent's todo list moves on; the next overview read says so.
      const topic = url.searchParams.get("topic") ?? "";
      if (!topics[topic]) return new Response("no such topic", { status: 404 });
      todos[topic] = { done: Number(url.searchParams.get("done") ?? 0), total: Number(url.searchParams.get("total") ?? 0) };
      emit({ type: "topic", topic: topics[topic] });
      return new Response("changed");
    }
    if (url.pathname === "/window") {
      // `n`: each chat's newest messages a snapshot carries, as the server's 20; `delay`: how late `older` answers; `hold`: not until `/older-release`.
      windowing.size = Number(url.searchParams.get("n") ?? 20);
      olderDelay.ms = Number(url.searchParams.get("delay") ?? 0);
      olderDelay.hold = url.searchParams.has("hold");
      return new Response("windowed");
    }
    if (url.pathname === "/unsent") {
      windowing.unsent = url.searchParams.get("topic") ?? "";
      return new Response("unsent");
    }
    if (url.pathname === "/older-release") {
      // The held `older` replies go, and the next ones answer as `/window` said, unheld.
      olderDelay.hold = false;
      for (const answer of olderDelay.held.splice(0)) answer();
      return new Response("released");
    }
    if (url.pathname === "/older") return new Response(JSON.stringify(olderRequests));
    if (url.pathname === "/history") {
      // What a chat says of its history (`state=unsaved`), or nothing.
      const topic = url.searchParams.get("topic");
      if (topic) {
        if (!topics[topic]) return new Response("no such topic", { status: 404 });
        const { lacks: _, ...rest } = topics[topic];
        const state = url.searchParams.get("state");
        topics[topic] = state ? { ...rest, lacks: state } : rest;
        emit({ type: "topic", topic: topics[topic] });
      }
      return new Response("set");
    }
    if (url.pathname === "/restart") {
      // The plugin restarts: a new epoch, and while no client is connected `add` messages reach `topic`.
      // A `topic` the world lacks starts as a new agent's chat, "Long chat".
      const topic = url.searchParams.get("topic");
      const count = Number(url.searchParams.get("add") ?? 0);
      if (topic && !topics[topic]) topics[topic] = { id: topic, title: "Long chat", state: "idle", group: "g-shop", master: false, read: "0", created_ms: Date.now() - 3_600_000 };
      // `forget=TOPIC`: that chat's waiting prompts are gone from memory; with `follow`, the router
      // still knows their IDs, which the snapshot lists.
      const forget = url.searchParams.get("forget");
      const waits = (m: J) => m.topic === forget && m.from === "owner" && m.receipt === "waiting";
      const gone = messages.filter(waits);
      messages.splice(0, messages.length, ...messages.filter((m) => !waits(m)));
      for (const ws of sockets) ws.close();
      restartLog();
      if (url.searchParams.has("follow")) followed.push(...gone.map(({ topic, id, receipt, cancellable }) => ({ topic, id, receipt, cancellable })));
      // `long=1`: the agent's replies are long Markdown, as a manager's reports are.
      const long = url.searchParams.get("long") === "1";
      for (let i = 0; i < count; i++) {
        const agent = i % 2 === 1;
        add({ topic, from: agent ? "agent" : "owner", ts: Date.now() - (count - i) * 1000, text: agent && long ? longReply(i) : `While away ${i}.`, format: agent && long ? "markdown" : "plain" });
      }
      return new Response("restarted");
    }
    if (url.pathname === "/many") {
      // Many live agents across six projects and every state, for the dashboard's smoothness checks.
      const n = Number(url.searchParams.get("n") ?? 120);
      const states = ["running", "running", "idle", "idle", "question", "approval", "running", "idle"];
      const names = ["atlas", "beacon", "cobalt", "delta", "ember", "fjord"];
      for (const name of names) if (!groups.some((g) => g.id === `g-${name}`)) groups.push({ id: `g-${name}`, name });
      for (let i = 0; i < n; i++) {
        const id = `many${i}`;
        topics[id] = { id, title: `Agent ${String(i + 1).padStart(3, "0")}`, state: states[i % states.length], group: `g-${names[i % names.length]}`, master: false, read: "0", created_ms: Date.now() - i * 60_000 };
        if (i % 3 === 0) todos[id] = { done: i % 5, total: 5 };
      }
      for (const ws of sockets) ws.close();
      return new Response("added");
    }
    if (url.pathname === "/exit") {
      // An agent exits on its own.
      const topic = topics[url.searchParams.get("topic") ?? ""];
      if (!topic) return new Response("no such topic", { status: 404 });
      topic.state = "exited";
      delete topic.tools;
      stoppedMs[topic.id] ??= Date.now();
      emit({ type: "topic", topic });
      return new Response("exited");
    }
    if (url.pathname === "/retitle") {
      // A chat's title changes, as an owner's rename elsewhere does.
      const topic = topics[url.searchParams.get("topic") ?? ""];
      if (!topic) return new Response("no such topic", { status: 404 });
      topic.title = url.searchParams.get("title") ?? topic.title;
      emit({ type: "topic", topic });
      return new Response("retitled");
    }
    if (url.pathname === "/forget") {
      // A chat is deleted elsewhere: its members keep naming it until the server says otherwise.
      const id = url.searchParams.get("topic") ?? "";
      if (!topics[id]) return new Response("no such topic", { status: 404 });
      delete topics[id];
      emit({ type: "topic_deleted", topic: id });
      return new Response("forgotten");
    }
    if (url.pathname === "/ask") {
      // The agent asks one of the `askable` questions now, its chat waiting on it.
      const topic = url.searchParams.get("topic") ?? "";
      const asked = askable[url.searchParams.get("question") ?? "release"];
      if (!topics[topic] || !asked) return new Response("no such topic or question", { status: 404 });
      setState(topic, "question");
      ask(topic, `${topic}-${newId()}`, structuredClone(asked.items), { then: asked.then, notes: asked.notes, dialog: asked.dialog });
      return new Response("asked");
    }
    if (url.pathname === "/start") {
      // The next new agents' start: a scenario of fixtures/kit/fast_create.json, its pace, a phase to stay in, and how long ago each phase began.
      setScript(url.searchParams);
      return new Response("scripted");
    }
    if (url.pathname === "/delay") {
      // Holds requests so tests see what waits for them: `request` is "<type>.<action>", "<type>", or "launch".
      const key = url.searchParams.get("request") ?? "";
      const ms = Number(url.searchParams.get("ms") ?? 0);
      if (ms > 0) delays[key] = ms;
      else delete delays[key];
      return new Response("delayed");
    }
    if (url.pathname === "/receipt") {
      // The newest owner prompt in a chat gets this receipt ("dropped", "waiting", "read", "cancelled", or none), as the worker learns it;
      // `cancellable` marks a waiting one Vendetta can still keep from the agent.
      const topic = url.searchParams.get("topic") ?? "t4";
      const owner = messages.findLast((m) => m.topic === topic && m.from === "owner" && !m.history);
      if (!owner) return new Response("no owner message", { status: 404 });
      receipt(owner, (url.searchParams.get("receipt") || undefined) as "dropped" | undefined, url.searchParams.has("cancellable"));
      return new Response(owner.id);
    }
    if (url.pathname === "/drop") {
      // The next frame of this type ("send") closes its connection unread, `times` times (1);
      // with `taken`, Vendetta takes it first and the connection closes before it answers.
      drops.set((url.searchParams.get("request") ?? "send") + (url.searchParams.has("taken") ? ":taken" : ""), Number(url.searchParams.get("times") ?? 1));
      return new Response("dropping");
    }
    if (url.pathname === "/sandbox") {
      // A project sandbox changes state: each of its chats' topic events follows.
      const name = url.searchParams.get("name") ?? "";
      const state = url.searchParams.get("state") ?? "running";
      const changed = Object.keys(sandboxes).filter((topic) => sandboxes[topic].name === name);
      for (const topic of changed) {
        sandboxes[topic] = { name, state };
        emit({ type: "topic", topic: topics[topic] });
      }
      return new Response(changed.length ? "changed" : "no such sandbox");
    }
    const crowded = crowdedRoute(url);
    if (crowded) return crowded;
    const grouped = groupsRoute(url);
    if (grouped) return grouped;
    const logged = logRoute(url);
    if (logged) return logged;
    const uploaded = uploadsRoute(url);
    if (uploaded) return uploaded;
    const media = serveMedia(request, url);
    if (media) return media;
    const pushed = pushRoute(url);
    if (pushed) return pushed;
    if (url.pathname === "/features") {
      // `voice_max_seconds` and `transcription`, as a server configured so says; clients see them once they reconnect.
      const seconds = url.searchParams.get("voice_max_seconds");
      if (seconds) features.voice_max_seconds = Number(seconds);
      const transcription = url.searchParams.get("transcription");
      if (transcription) features.transcription = transcription === "true";
      // `web_push=off`: a server with Web Push turned off.
      if (url.searchParams.get("web_push") === "off") delete features.web_push_key;
      // `admin=false`: a device of a person who is not the admin, with the sharing world on.
      const admin = url.searchParams.get("admin");
      if (admin === "false") delete features.admin;
      else if (admin) features.admin = true;
      return Response.json(features);
    }
    if (url.pathname === "/photos") {
      // The photos sent so far: their declared type, the type their bytes are, and their size.
      return Response.json(sentPhotos);
    }
    if (url.pathname === "/voices") {
      // The voice notes sent so far, as `voices` records them.
      return Response.json(voices);
    }
    if (url.pathname === "/fail") {
      // Refuses a request, as "<type>.<action>", with the given message; a narration ("narrate") first sends `after` pieces.
      const key = url.searchParams.get("request") ?? "";
      // `clear` lets it through again.
      if (url.searchParams.has("clear")) {
        delete failures[key];
        return new Response("cleared");
      }
      // `reason` refuses it as the worker does for a project sandbox (`sandbox_stopped`, …).
      failures[key] = { message: url.searchParams.get("message") ?? "Refused", after: Number(url.searchParams.get("after") ?? 0), ...(url.searchParams.get("reason") && { reason: url.searchParams.get("reason")! }) };
      return new Response("failing");
    }
    if (new URL(request.url).pathname === "/hub-task") {
      // A task added elsewhere (Telegram, Master): the server's hub watch sends the changed list.
      tasks.push({ id: `task-${tasks.length + 1}`, hash: "hx", title: "Answer the supplier", status: "open", priority: "normal", project_ids: ["acme-art.shop"] });
      emit({ type: "tasks", available: true, tasks: tasks.filter((t) => t.status !== "done" && t.status !== "canceled"), timezone: tasksZone, as_of: new Date().toISOString(), pending: 0 });
      return new Response("added");
    }
    const lost = lostRequest(url, sockets, (owner) => {
      // Gone with the restart, as the server's memory of it.
      const at = messages.indexOf(owner);
      if (at >= 0) messages.splice(at, 1);
    });
    if (lost) return lost;
    const link = linkRequest(url, sockets);
    if (link) return link;
    const fleetAnswer = fleetRequest(url, sockets);
    if (fleetAnswer) return fleetAnswer;
    if (url.pathname === "/v1" && (refused() || coordinatorDown(url))) return new Response("Unavailable", { status: 503 });
    if (url.pathname === "/v1" && server.upgrade(request, { data: { authed: false, worker: workerOf(url), host: request.headers.get("host") } })) return undefined;
    return new Response("Not found", { status: 404 });
  },
  websocket: {
    maxPayloadLength: 48 * 1024 * 1024,
    open(ws: any) {
      if (ws.data.elevenlabs) return elevenLabsOpen(ws);
      sockets.add(ws);
    },
    close(ws: any) {
      if (ws.data.elevenlabs) return elevenLabsClose(ws);
      sockets.delete(ws);
      voiceDropped(ws);
    },
    message(ws: any, raw) {
      if (ws.data.elevenlabs) return elevenLabsMessage(ws, String(raw));
      if (silent(ws)) return;
      let frame: J;
      try {
        frame = JSON.parse(String(raw));
      } catch {
        return out(ws, JSON.stringify({ type: "error", code: "invalid", message: "Invalid message" }));
      }
      // Deaf: a send reaches the socket and goes unread.
      if (deaf(frame)) return;
      hear(frame);
      if (!ws.data.authed) {
        if (frame.type === "pair") {
          if (String(frame.code).toUpperCase() !== CODE) {
            out(ws, JSON.stringify({ type: "error", code: "pairing", message: "That pairing code is not valid" }));
            return ws.close();
          }
          ws.data.authed = true;
          out(ws, JSON.stringify({ type: "paired", device: custom.device ?? "mock-web", token: TOKEN }));
          out(ws, JSON.stringify(renumbered(ws, { ...snapshot(), ...fleetFields(ws) })));
          tellLost(ws, out);
          return sendUi(ws);
        }
        if (frame.type === "hello" && frame.token === TOKEN) {
          ws.data.authed = true;
          ws.data.liveDiffs = frame.live_diffs !== false;
          const cursor = Number(frame.cursor ?? 0);
          if (frame.epoch === epoch && log.length && cursor >= log[0].seq - 1) {
            out(ws, JSON.stringify({ type: "welcome", epoch, seq, device: custom.device ?? "mock-web", features, harnesses: HARNESSES, web_base: WEB_BASE, ...listField(), ...fleetFields(ws) }));
            // Missed events come as one batch, like the server's.
            const missed = log.filter((entry) => entry.seq > cursor).map((entry) => entry.frame);
            if (missed.length === 1) out(ws, missed[0]);
            else if (missed.length) out(ws, `{"type":"events","seq":${seq},"events":[${missed.join(",")}]}`);
            tellLost(ws, out);
            return sendUi(ws);
          }
          out(ws, JSON.stringify(renumbered(ws, { ...snapshot(), ...fleetFields(ws) })));
          tellLost(ws, out);
          return sendUi(ws);
        }
        out(ws, JSON.stringify({ type: "error", code: "unauthorized", message: "This device is not paired" }));
        return ws.close();
      }
      if (dropOnce(frame.type)) return ws.close();
      // The same command again runs nothing: it hears its first reply.
      if (repeated(ws, frame, out)) return;
      if (dropOnce(`${frame.type}:taken`)) {
        ws.close();
        return void handle(ws, frame);
      }
      // `log.earlier`: a page of the log before the newest one.
      const key = frame.type === "log" && frame.args?.before !== undefined && "log.earlier" in failures ? "log.earlier" : `${frame.type}.${frame.action}`;
      // The server refuses a queue change with an error; its `queue_result` is always a yes.
      const respond = () =>
        key in failures && frame.type === "queue" ? out(ws, JSON.stringify({ type: "error", code: "request", request: "queue", id: frame.request, message: failures[key].message })) :
        key in failures ? out(ws, JSON.stringify({ type: `${frame.type}_result`, request: frame.request, action: frame.action, ok: false, uncertain: false, message: failures[key].message, ...(failures[key].reason && { reason: failures[key].reason }) })) : handle(ws, frame);
      const lag = delays[key] ?? delays[frame.type] ?? 0;
      if (lag) return void later(respond, lag);
      respond();
    },
  },
});

// Keep the list alive: the running agent's tool calls start and finish, one at a time or two at once.
const toolCycle: J[][] = [
  [{ name: "Bash", detail: "bun run e2e --grep 'working line'" }],
  [{ name: "Bash", detail: "bun run e2e --grep 'working line'", done: true }],
  [{ name: "Edit", detail: "web/src/ui/Bars.tsx" }],
  [{ name: "Edit", detail: "web/src/ui/Bars.tsx" }, { name: "Read", detail: "web/src/styles/app.css" }],
  [{ name: "Read", detail: "web/src/styles/app.css" }],
  [{ name: "Grep", detail: "working__tool in web/src" }],
];
if (!process.env.MOCK_QUIET) {
  let next = 1;
  const cycle = setInterval(() => {
    if (topics.t1?.state !== "running") return clearInterval(cycle);
    setTools("t1", toolCycle[next++ % toolCycle.length]);
  }, 3000);
}
// Its subagents work beside it: one reading, one waiting on a dialog, one started minutes ago.
if (!process.env.MOCK_QUIET) setSubagents("t1", demoSubagents(Date.now()));
if (!process.env.MOCK_QUIET) demoJobs("t1");
// And finishes its turn a little later.
if (!process.env.MOCK_QUIET) setTimeout(() => {
  emit({ type: "message", message: add({ topic: "t1", from: "agent", ts: Date.now(), text: "The composer is wired. Voice notes record as WAV and send in one tap." }) });
  setState("t1", "idle");
}, 45_000);

console.log(`mock app endpoint on ws://127.0.0.1:${served.port}/v1 (pair code ${CODE})`);

/** A long Markdown reply, as a manager's report: headings, a list, inline code, a code block, and a quote. */
function longReply(n: number) {
  const items = Array.from({ length: 8 }, (_, i) => `- **#${n * 8 + i} item ${i}:** built on branch \`issue-${n}-${i}\`, but its full checks haven't run, so it's not merged. The design is decided (a Cancel button in the bot, "N waiting" plus cancel all in the chooser) but not built.`);
  return [
    `## Status ${n}`,
    "",
    `While away ${n}. Everything merged to local \`main\` since the last report, checked with \`python3 tests/run.py --changed main --run\`.`,
    "",
    ...items,
    "",
    "### Next",
    "",
    "1. Run `sudo xcodebuild -runFirstLaunch` once so the app tests run in CI.",
    "2. Auto-resend on reconnect, attachments and other commands.",
    "",
    "```swift",
    "let rows = model.rows(topic, options(rows: shown))",
    "```",
    "",
    "> My team is empty; the next batch starts from branch `scope-wip`.",
  ].join("\n");
}
